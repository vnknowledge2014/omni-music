//! Graph Agent Protocol (`GAP 0.1.0-rc.1`) execution gateway for Omni Music.
//!
//! Milestone 2 establishes the isolated SQLite WAL stores (`stores`), task-local verified caller
//! identity + C1/C2 sanitization (`caller_ctx`), non-blocking async System-1 HTTP transport
//! (`s1_transport`), schema-aware mutation result projection (`schema_projector`), Cedar-backed
//! visibility & MCP spotlighting (`visibility`), and [`OmniGapEngine`] (`engine`).

pub mod a2a_backend;
pub mod caller_ctx;
pub mod embeddings;
pub mod engine;
pub mod engine_extensions;
pub mod http;
pub mod ipc;
pub mod lan_cert;
pub mod peer_inbound;
pub mod s1_transport;
pub mod schema_projector;
pub mod stores;
pub mod visibility;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod m4_http_agent_tests;

pub use caller_ctx::{
    OMNI_CALLER_CTX, OMNI_TENANT_ID, OmniCallerCtx, caller_ctx_from_request, current_caller_ctx,
    omni_tenant_id, sanitize_graphql_inputs, sanitize_json_args_c1_c2, scope_caller_ctx,
};
pub use engine::{
    BranchRegistration, MultilingualElementSearch, OMNI_MAX_HOPS, OMNI_NODE_ID, OmniGapEngine,
    fold_vi_to_ascii,
};
pub use s1_transport::{
    DEFAULT_S1_MAX_RESPONSE_BYTES, OMNI_LAYA_PATH_SUFFIX, ReqwestDecisionTransport,
    omni_laya_backend, omni_laya_config,
};
pub use schema_projector::{
    coerce_value_to_graphql_type, project_mutation_result, unwrap_root_value_envelope,
};
pub use stores::{A2A_PQC_KEY_FILENAME, APPROVAL_KEY_FILENAME, OmniGapStores};
pub use visibility::{
    OMNI_AUTO_APPROVE_POLICIES, OMNI_CEDAR_POLICIES, OmniMcpVisibility, OmniVisibility,
    classification_for_operation, omni_cedar_schema, omni_mcp_facade_config,
};
