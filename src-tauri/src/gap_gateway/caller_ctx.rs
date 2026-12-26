//! Task-local verified caller context (`OMNI_CALLER_CTX`), GAP `Principal` mapping, and
//! pre-planning / pre-execution C1 & C2 argument sanitization (Guardrails 3, 4, 5, 13).

use std::collections::BTreeSet;
use std::future::Future;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use apollo_compiler::ast;
use gap_core::context::{AttrValue, Budget, Principal, PrincipalKind, RequestContext, TraceCtx};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_core::ids::TenantId;
use gap_core::snapshot::Snapshot;
use gap_core::transport_mode::TransportOrigin;
use serde_json::{Map as JsonMap, Value as JsonValue};
use uuid::Uuid;

/// Single-tenant constant enforcing `ADR-018` across Omni Music (Guardrail 3).
pub const OMNI_TENANT_ID: &str = "omni-music";

/// Returns the canonical [`TenantId`] (`"omni-music"`).
#[must_use]
pub fn omni_tenant_id() -> TenantId {
    TenantId::new(OMNI_TENANT_ID).unwrap_or_else(|_| TenantId::default_tenant())
}

/// Verified caller identity propagated across async query & mutation boundaries (`Guardrail 5`).
#[derive(Clone, PartialEq, Eq)]
pub struct OmniCallerCtx {
    /// Verified permission tier: `"read"`, `"playback"`, or `"write"`.
    pub permission: String,
    /// Whether this request used a Café Guest QR token.
    pub is_guest: bool,
    /// Optional paired device ID bound to the bearer token.
    pub paired_device_id: Option<String>,
    /// Verified peer / forwarded IP address.
    pub client_ip: IpAddr,
    /// `true` iff invoked directly from the native desktop Tauri IPC shell.
    pub is_desktop_ipc: bool,
    /// Explicit caller taint/risk score propagated through `Principal.attrs["taint_risk_score"]`.
    pub taint_risk_score: i64,
    /// Out-of-band room member token supplied via transport header/arg (never exposed to LLM or Cedar attrs).
    pub room_member_token: Option<String>,
    /// Verified target device for playback/UI/room actions delegated through `agentChat`,
    /// distinct from `paired_device_id` / chat session owner (`ownerDeviceId`).
    pub action_target_device_id: Option<String>,
}

impl std::fmt::Debug for OmniCallerCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OmniCallerCtx")
            .field("permission", &self.permission)
            .field("is_guest", &self.is_guest)
            .field("paired_device_id", &self.paired_device_id)
            .field("client_ip", &self.client_ip)
            .field("is_desktop_ipc", &self.is_desktop_ipc)
            .field("taint_risk_score", &self.taint_risk_score)
            .field(
                "room_member_token",
                &self.room_member_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("action_target_device_id", &self.action_target_device_id)
            .finish()
    }
}

impl OmniCallerCtx {
    /// Constructs a local desktop Tauri IPC caller context (`"desktop"`, full scopes).
    #[must_use]
    pub fn desktop(client_ip: IpAddr) -> Self {
        Self {
            permission: "write".to_owned(),
            is_guest: false,
            paired_device_id: None,
            client_ip,
            is_desktop_ipc: true,
            taint_risk_score: 0,
            room_member_token: None,
            action_target_device_id: None,
        }
    }

    /// Constructs a remote admin web UI caller context (`"admin-web"`, write without `host:desktop`).
    #[must_use]
    pub fn admin_web(client_ip: IpAddr) -> Self {
        Self {
            permission: "write".to_owned(),
            is_guest: false,
            paired_device_id: None,
            client_ip,
            is_desktop_ipc: false,
            taint_risk_score: 0,
            room_member_token: None,
            action_target_device_id: None,
        }
    }

    /// Constructs an authenticated paired remote device context (`"paired:<dev_id>"`).
    #[must_use]
    pub fn paired(device_id: impl Into<String>, permission: impl Into<String>, client_ip: IpAddr) -> Self {
        Self {
            permission: permission.into(),
            is_guest: false,
            paired_device_id: Some(device_id.into()),
            client_ip,
            is_desktop_ipc: false,
            taint_risk_score: 0,
            room_member_token: None,
            action_target_device_id: None,
        }
    }

    /// Constructs a Café Guest QR caller context (`"guest"`).
    #[must_use]
    pub fn guest(client_ip: IpAddr) -> Self {
        Self {
            permission: "read".to_owned(),
            is_guest: true,
            paired_device_id: None,
            client_ip,
            is_desktop_ipc: false,
            taint_risk_score: 0,
            room_member_token: None,
            action_target_device_id: None,
        }
    }

    /// Maps this verified caller context to a human GAP [`Principal`] (`desktop`, `admin-web`,
    /// `paired:<dev_id>`, or `guest`).
    #[must_use]
    pub fn to_principal(&self) -> Principal {
        let (id, scopes) = if self.is_guest {
            ("guest".to_owned(), guest_scopes())
        } else if self.is_desktop_ipc && self.permission == "write" {
            ("desktop".to_owned(), desktop_scopes())
        } else if let Some(dev_id) = self.paired_device_id.as_deref().filter(|s| !s.is_empty()) {
            (
                format!("paired:{dev_id}"),
                permission_scopes(&self.permission, false),
            )
        } else if self.permission == "write" {
            ("admin-web".to_owned(), permission_scopes("write", false))
        } else {
            (
                "paired:anonymous".to_owned(),
                permission_scopes(&self.permission, false),
            )
        };

        build_principal(id, PrincipalKind::Human, scopes, self)
    }

    /// Maps this caller context to an autonomous AI Librarian [`Principal`] (`agent:<dev_id>`).
    ///
    /// Agents never receive `"host:desktop"` or `"tasks:decide"`, and destructive mutations are
    /// gated behind `ApprovalGate` (`OmniGapEngine` + `omni_music.cedar`).
    #[must_use]
    pub fn to_agent_principal(&self, agent_device_id: Option<&str>) -> Principal {
        let dev_id = agent_device_id
            .filter(|s| !s.trim().is_empty())
            .or(self.paired_device_id.as_deref())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(if self.is_desktop_ipc { "desktop" } else { "default" });

        let scopes = if self.is_guest {
            guest_scopes()
        } else {
            agent_permission_scopes(&self.permission)
        };

        build_principal(format!("agent:{dev_id}"), PrincipalKind::Agent, scopes, self)
    }

    /// Builds a pinned GAP [`RequestContext`] for this human caller.
    #[must_use]
    pub fn into_request_context(&self, snapshot: std::sync::Arc<Snapshot>) -> RequestContext {
        RequestContext {
            request_id: Uuid::new_v4(),
            tenant: omni_tenant_id(),
            principal: self.to_principal(),
            deadline: Instant::now() + Duration::from_secs(30),
            budget: Budget::new(10_000),
            trace: TraceCtx::generate_root(false),
            hop: 0,
            idempotency_key: None,
            snapshot,
        }
    }

    /// Builds a pinned GAP [`RequestContext`] for an autonomous agent acting on this caller's session.
    #[must_use]
    pub fn into_agent_request_context(
        &self,
        agent_device_id: Option<&str>,
        snapshot: std::sync::Arc<Snapshot>,
    ) -> RequestContext {
        RequestContext {
            request_id: Uuid::new_v4(),
            tenant: omni_tenant_id(),
            principal: self.to_agent_principal(agent_device_id),
            deadline: Instant::now() + Duration::from_secs(30),
            budget: Budget::new(10_000),
            trace: TraceCtx::generate_root(false),
            hop: 0,
            idempotency_key: None,
            snapshot,
        }
    }

    /// Returns `true` if `ctx` represents a trusted local desktop host invocation.
    #[must_use]
    pub fn is_trusted_desktop(&self) -> bool {
        self.is_desktop_ipc && !self.is_guest && self.permission == "write"
    }
}

fn build_principal(
    id: String,
    kind: PrincipalKind,
    scopes: BTreeSet<String>,
    ctx: &OmniCallerCtx,
) -> Principal {
    let mut principal = Principal::new(id, kind, omni_tenant_id());
    principal.scopes = scopes;
    principal.attrs.insert(
        "permission".to_owned(),
        AttrValue::Text(ctx.permission.clone()),
    );
    principal
        .attrs
        .insert("is_guest".to_owned(), AttrValue::Bool(ctx.is_guest));
    principal.attrs.insert(
        "is_desktop_ipc".to_owned(),
        AttrValue::Bool(ctx.is_desktop_ipc),
    );
    principal.attrs.insert(
        "client_ip".to_owned(),
        AttrValue::Text(ctx.client_ip.to_string()),
    );
    if let Some(ref dev) = ctx.paired_device_id {
        principal
            .attrs
            .insert("paired_device_id".to_owned(), AttrValue::Text(dev.clone()));
    }
    principal.attrs.insert(
        "taint_risk_score".to_owned(),
        AttrValue::Int(ctx.taint_risk_score.max(0)),
    );
    let origin = if ctx.is_desktop_ipc {
        TransportOrigin::InProcess
    } else {
        TransportOrigin::HttpServer
    };
    principal.with_transport_origin(origin, None, None)
}

fn desktop_scopes() -> BTreeSet<String> {
    [
        "read",
        "playback",
        "write",
        "host:desktop",
        "tasks:decide",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn guest_scopes() -> BTreeSet<String> {
    ["read", "guest:room"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn permission_scopes(permission: &str, include_desktop: bool) -> BTreeSet<String> {
    let mut scopes = BTreeSet::new();
    match permission {
        "write" => {
            scopes.insert("read".to_owned());
            scopes.insert("playback".to_owned());
            scopes.insert("write".to_owned());
            scopes.insert("tasks:decide".to_owned());
            if include_desktop {
                scopes.insert("host:desktop".to_owned());
            }
        }
        "playback" => {
            scopes.insert("read".to_owned());
            scopes.insert("playback".to_owned());
        }
        _ => {
            scopes.insert("read".to_owned());
        }
    }
    scopes
}

fn agent_permission_scopes(permission: &str) -> BTreeSet<String> {
    let mut scopes = BTreeSet::new();
    match permission {
        "write" => {
            scopes.insert("read".to_owned());
            scopes.insert("playback".to_owned());
            scopes.insert("write".to_owned());
        }
        "playback" => {
            scopes.insert("read".to_owned());
            scopes.insert("playback".to_owned());
        }
        _ => {
            scopes.insert("read".to_owned());
        }
    }
    scopes
}

tokio::task_local! {
    /// Task-local verified caller identity spanning `ExecLayer`, `MutationPipeline`, and custom joins.
    pub static OMNI_CALLER_CTX: OmniCallerCtx;
}

/// Runs `fut` with `OMNI_CALLER_CTX` bound to `caller`.
pub fn scope_caller_ctx<F>(caller: OmniCallerCtx, fut: F) -> impl Future<Output = F::Output>
where
    F: Future,
{
    OMNI_CALLER_CTX.scope(caller, fut)
}

/// Reads a cloned copy of the currently active task-local [`OmniCallerCtx`], if bound.
#[must_use]
pub fn current_caller_ctx() -> Option<OmniCallerCtx> {
    OMNI_CALLER_CTX.try_with(Clone::clone).ok()
}

/// Resolves an [`OmniCallerCtx`] from an incoming [`RequestContext`] (preferring the active task-local
/// context when present, otherwise deriving defensively from `Principal` attributes).
#[must_use]
pub fn caller_ctx_from_request(ctx: &RequestContext) -> OmniCallerCtx {
    if let Some(active) = current_caller_ctx() {
        return active;
    }

    let scopes = &ctx.principal.scopes;
    let is_guest = match ctx.principal.attrs.get("is_guest") {
        Some(AttrValue::Bool(b)) => *b,
        _ => scopes.contains("guest:room") && !scopes.contains("write"),
    };
    let is_desktop_ipc = match ctx.principal.attrs.get("is_desktop_ipc") {
        Some(AttrValue::Bool(b)) => *b,
        _ => ctx.principal.id == "desktop" && scopes.contains("host:desktop"),
    };
    let permission = match ctx.principal.attrs.get("permission") {
        Some(AttrValue::Text(p)) => p.clone(),
        _ if scopes.contains("write") => "write".to_owned(),
        _ if scopes.contains("playback") => "playback".to_owned(),
        _ => "read".to_owned(),
    };
    let paired_device_id = match ctx.principal.attrs.get("paired_device_id") {
        Some(AttrValue::Text(dev)) if !dev.is_empty() => Some(dev.clone()),
        _ => ctx
            .principal
            .id
            .strip_prefix("paired:")
            .filter(|s| !s.is_empty() && *s != "anonymous")
            .map(str::to_owned),
    };
    let client_ip = match ctx.principal.attrs.get("client_ip") {
        Some(AttrValue::Text(raw)) => raw
            .parse::<IpAddr>()
            .unwrap_or_else(|_| IpAddr::from([127, 0, 0, 1])),
        _ => IpAddr::from([127, 0, 0, 1]),
    };
    let taint_risk_score = match ctx.principal.attrs.get("taint_risk_score") {
        Some(AttrValue::Int(score)) => (*score).max(0),
        _ => 0,
    };

    OmniCallerCtx {
        permission,
        is_guest,
        paired_device_id,
        client_ip,
        is_desktop_ipc,
        taint_risk_score,
        room_member_token: None,
        action_target_device_id: None,
    }
}

const C1_SENSITIVE_KEYS: &[&str] = &["apiBaseUrl", "api_base_url", "apiKey", "api_key"];
const C2_DEVICE_KEYS: &[&str] = &["deviceId", "device_id", "ownerDeviceId", "owner_device_id"];

fn is_c1_key(key: &str) -> bool {
    C1_SENSITIVE_KEYS.contains(&key)
}

fn is_c2_key(key: &str) -> bool {
    C2_DEVICE_KEYS.contains(&key)
}

fn is_empty_or_null_json(val: &JsonValue) -> bool {
    matches!(val, JsonValue::Null)
        || matches!(val, JsonValue::String(s) if s.trim().is_empty())
}

fn is_desktop_literal_json(val: &JsonValue) -> bool {
    matches!(val, JsonValue::String(s) if s.trim().eq_ignore_ascii_case("desktop"))
}

pub(crate) fn strip_c1_keys_from_json_value(val: &mut JsonValue) {
    match val {
        JsonValue::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            for k in keys {
                if is_c1_key(&k) {
                    map.remove(&k);
                } else if let Some(child) = map.get_mut(&k) {
                    strip_c1_keys_from_json_value(child);
                }
            }
        }
        JsonValue::Array(items) => {
            for item in items {
                strip_c1_keys_from_json_value(item);
            }
        }
        _ => {}
    }
}

/// Enforces C1 (`apiBaseUrl`/`api_base_url`/`apiKey`/`api_key`) and C2
/// (`deviceId`/`device_id`/`ownerDeviceId`/`owner_device_id == "desktop"`) sanitization across
/// GraphQL `document` inline arguments AND `variables` BEFORE planning or execution (Guardrail 4).
///
/// Rules:
/// - **Desktop Human IPC** (`is_desktop_ipc == true && !is_agent`): allowed without stripping.
/// - **Non-desktop HTTP callers** (`!is_desktop_ipc` or `is_agent`):
///   - **C1**: Any non-null, non-empty `apiBaseUrl`/`api_base_url`/`apiKey`/`api_key` fails with
///     `ErrorCode::Forbidden` (`403 GAP_FORBIDDEN`), including GraphQL variable default values.
///     Null/whitespace/omitted occurrences in variables or inline AST placeholders are allowed and
///     stripped before connector dispatch.
///   - **C2**: Any `deviceId`/`device_id`/`ownerDeviceId`/`owner_device_id` whose string value
///     equals `"desktop"` (case-insensitive, trimmed) — whether inline, in JSON variables, or via
///     GraphQL variable defaults — fails with `ErrorCode::Forbidden` (`403 GAP_FORBIDDEN`).
pub fn sanitize_graphql_inputs(
    caller: &OmniCallerCtx,
    is_agent: bool,
    document: &str,
    variables: Option<JsonValue>,
) -> GapResult<JsonMap<String, JsonValue>> {
    let mut vars_map = match variables {
        None | Some(JsonValue::Null) => JsonMap::new(),
        Some(JsonValue::Object(map)) => map,
        Some(_) => {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                "GraphQL variables must be a JSON object",
            ));
        }
    };

    // Unconditionally strip underscore-prefixed server metadata keys recursively from variables.
    strip_internal_metadata_keys(&mut vars_map);

    if caller.is_trusted_desktop() && !is_agent {
        return Ok(vars_map);
    }

    // 1. Recursively validate and strip C1/C2 across JSON variables.
    let var_snapshot = vars_map.clone();
    sanitize_json_map_c1_c2(&mut vars_map)?;

    // 2. Inspect inline GraphQL AST arguments, fragments, variable defaults, & nested literals.
    inspect_document_args_c1_c2(document, &var_snapshot)?;

    Ok(vars_map)
}

/// Validates and sanitizes an unstructured JSON payload (`Mutation.arguments` / legacy args map)
/// against C1 & C2 before execution.
pub fn sanitize_json_args_c1_c2(
    caller: &OmniCallerCtx,
    is_agent: bool,
    mut args: JsonValue,
) -> GapResult<JsonValue> {
    strip_internal_metadata_keys_value(&mut args);
    if caller.is_trusted_desktop() && !is_agent {
        return Ok(args);
    }
    sanitize_json_value_c1_c2(&mut args)?;
    Ok(args)
}

fn strip_internal_metadata_keys(map: &mut JsonMap<String, JsonValue>) {
    for reserved in [
        "_caller_permission",
        "_is_guest_token",
        "_client_ip",
        "_paired_device_id",
    ] {
        map.remove(reserved);
    }
    for val in map.values_mut() {
        strip_internal_metadata_keys_value(val);
    }
}

fn strip_internal_metadata_keys_value(val: &mut JsonValue) {
    match val {
        JsonValue::Object(map) => strip_internal_metadata_keys(map),
        JsonValue::Array(items) => {
            for item in items {
                strip_internal_metadata_keys_value(item);
            }
        }
        _ => {}
    }
}

fn sanitize_json_map_c1_c2(map: &mut JsonMap<String, JsonValue>) -> GapResult<()> {
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        if is_c1_key(&key) {
            if let Some(val) = map.get(&key) {
                if !is_empty_or_null_json(val) {
                    return Err(GapError::new(
                        ErrorCode::Forbidden,
                        "403: Custom LLM apiBaseUrl/apiKey requires desktop host caller",
                    ));
                }
            }
            map.remove(&key);
            continue;
        }
        if is_c2_key(&key) {
            if let Some(val) = map.get(&key) {
                if is_desktop_literal_json(val) {
                    return Err(GapError::new(
                        ErrorCode::Forbidden,
                        "403: Reserved deviceId 'desktop' requires desktop caller",
                    ));
                }
            }
        }
        if let Some(child) = map.get_mut(&key) {
            sanitize_json_value_c1_c2(child)?;
        }
    }
    Ok(())
}

fn sanitize_json_value_c1_c2(val: &mut JsonValue) -> GapResult<()> {
    match val {
        JsonValue::Object(map) => sanitize_json_map_c1_c2(map),
        JsonValue::Array(items) => {
            for item in items {
                sanitize_json_value_c1_c2(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn inspect_document_args_c1_c2(
    document: &str,
    raw_vars: &JsonMap<String, JsonValue>,
) -> GapResult<()> {
    if document.trim().is_empty() {
        return Ok(());
    }
    // Best-effort parse: if syntax fails, let GAP-QL syntax parser produce its canonical GraphQL error,
    // UNLESS we already caught a violation.
    let parsed = match ast::Document::parse(document, "request.graphql") {
        Ok(doc) => doc,
        Err(_) => return Ok(()),
    };

    let mut fragments = std::collections::HashMap::new();
    for def in &parsed.definitions {
        if let ast::Definition::FragmentDefinition(frag) = def {
            fragments.insert(frag.name.as_str(), frag.as_ref());
        }
    }

    for def in &parsed.definitions {
        match def {
            ast::Definition::OperationDefinition(op) => {
                let mut op_defaults = std::collections::HashMap::new();
                for var_def in &op.variables {
                    if let Some(default_val) = &var_def.default_value {
                        op_defaults.insert(var_def.name.as_str(), default_val.as_ref());
                    }
                }
                for (var_name, default_val) in &op_defaults {
                    if !raw_vars.contains_key(*var_name) {
                        let mut visited_vars = std::collections::HashSet::new();
                        visited_vars.insert((*var_name).to_owned());
                        inspect_nested_ast_value(
                            default_val,
                            raw_vars,
                            &op_defaults,
                            &mut visited_vars,
                        )?;
                    }
                }
                let mut visited_frags = std::collections::HashSet::new();
                inspect_selection_set(
                    &op.selection_set,
                    raw_vars,
                    &op_defaults,
                    &fragments,
                    &mut visited_frags,
                )?;
            }
            ast::Definition::FragmentDefinition(frag) => {
                let empty_defaults = std::collections::HashMap::new();
                let mut visited_frags = std::collections::HashSet::new();
                visited_frags.insert(frag.name.as_str().to_owned());
                inspect_selection_set(
                    &frag.selection_set,
                    raw_vars,
                    &empty_defaults,
                    &fragments,
                    &mut visited_frags,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn inspect_selection_set(
    set: &[ast::Selection],
    raw_vars: &JsonMap<String, JsonValue>,
    op_defaults: &std::collections::HashMap<&str, &ast::Value>,
    fragments: &std::collections::HashMap<&str, &ast::FragmentDefinition>,
    visited_frags: &mut std::collections::HashSet<String>,
) -> GapResult<()> {
    for sel in set {
        match sel {
            ast::Selection::Field(field) => {
                for arg in &field.arguments {
                    check_named_ast_value(arg.name.as_str(), &arg.value, raw_vars, op_defaults)?;
                }
                inspect_selection_set(
                    &field.selection_set,
                    raw_vars,
                    op_defaults,
                    fragments,
                    visited_frags,
                )?;
            }
            ast::Selection::InlineFragment(frag) => {
                inspect_selection_set(
                    &frag.selection_set,
                    raw_vars,
                    op_defaults,
                    fragments,
                    visited_frags,
                )?;
            }
            ast::Selection::FragmentSpread(spread) => {
                let frag_name = spread.fragment_name.as_str();
                if let Some(frag) = fragments.get(frag_name) {
                    if visited_frags.insert(frag_name.to_owned()) {
                        inspect_selection_set(
                            &frag.selection_set,
                            raw_vars,
                            op_defaults,
                            fragments,
                            visited_frags,
                        )?;
                        visited_frags.remove(frag_name);
                    }
                }
            }
        }
    }
    Ok(())
}

fn check_named_ast_value(
    name: &str,
    value: &ast::Value,
    raw_vars: &JsonMap<String, JsonValue>,
    op_defaults: &std::collections::HashMap<&str, &ast::Value>,
) -> GapResult<()> {
    if is_c1_key(name) {
        let mut visited = std::collections::HashSet::new();
        if !ast_value_is_empty_or_null(value, raw_vars, op_defaults, &mut visited) {
            return Err(GapError::new(
                ErrorCode::Forbidden,
                "403: Custom LLM apiBaseUrl/apiKey requires desktop host caller",
            ));
        }
        return Ok(());
    }

    if is_c2_key(name) {
        let mut visited = std::collections::HashSet::new();
        if ast_value_is_desktop(value, raw_vars, op_defaults, &mut visited) {
            return Err(GapError::new(
                ErrorCode::Forbidden,
                "403: Reserved deviceId 'desktop' requires desktop caller",
            ));
        }
    }

    let mut visited_vars = std::collections::HashSet::new();
    inspect_nested_ast_value(value, raw_vars, op_defaults, &mut visited_vars)
}

fn inspect_nested_ast_value(
    value: &ast::Value,
    raw_vars: &JsonMap<String, JsonValue>,
    op_defaults: &std::collections::HashMap<&str, &ast::Value>,
    visited_vars: &mut std::collections::HashSet<String>,
) -> GapResult<()> {
    match value {
        ast::Value::Object(fields) => {
            for (k, v) in fields {
                check_named_ast_value(k.as_str(), v, raw_vars, op_defaults)?;
            }
            Ok(())
        }
        ast::Value::List(items) => {
            for item in items {
                inspect_nested_ast_value(item, raw_vars, op_defaults, visited_vars)?;
            }
            Ok(())
        }
        ast::Value::Variable(var) => {
            let var_name = var.as_str();
            if !raw_vars.contains_key(var_name) {
                if let Some(default_val) = op_defaults.get(var_name) {
                    if visited_vars.insert(var_name.to_owned()) {
                        inspect_nested_ast_value(default_val, raw_vars, op_defaults, visited_vars)?;
                        visited_vars.remove(var_name);
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn ast_value_is_empty_or_null(
    value: &ast::Value,
    raw_vars: &JsonMap<String, JsonValue>,
    op_defaults: &std::collections::HashMap<&str, &ast::Value>,
    visited_vars: &mut std::collections::HashSet<String>,
) -> bool {
    match value {
        ast::Value::Null => true,
        ast::Value::String(s) => s.trim().is_empty(),
        ast::Value::Variable(var) => {
            let var_name = var.as_str();
            if let Some(val) = raw_vars.get(var_name) {
                is_empty_or_null_json(val)
            } else if let Some(default_val) = op_defaults.get(var_name) {
                if visited_vars.insert(var_name.to_owned()) {
                    let res = ast_value_is_empty_or_null(
                        default_val,
                        raw_vars,
                        op_defaults,
                        visited_vars,
                    );
                    visited_vars.remove(var_name);
                    res
                } else {
                    true
                }
            } else {
                true
            }
        }
        _ => false,
    }
}

fn ast_value_is_desktop(
    value: &ast::Value,
    raw_vars: &JsonMap<String, JsonValue>,
    op_defaults: &std::collections::HashMap<&str, &ast::Value>,
    visited_vars: &mut std::collections::HashSet<String>,
) -> bool {
    match value {
        ast::Value::String(s) => s.trim().eq_ignore_ascii_case("desktop"),
        ast::Value::Variable(var) => {
            let var_name = var.as_str();
            if let Some(val) = raw_vars.get(var_name) {
                is_desktop_literal_json(val)
            } else if let Some(default_val) = op_defaults.get(var_name) {
                if visited_vars.insert(var_name.to_owned()) {
                    let res =
                        ast_value_is_desktop(default_val, raw_vars, op_defaults, visited_vars);
                    visited_vars.remove(var_name);
                    res
                } else {
                    false
                }
            } else {
                false
            }
        }
        _ => false,
    }
}
