//! Cedar-backed visibility projection (`gap_ql::Visibility` + `gap_mcp::inbound::Visibility`)
//! and MCP spotlighting helper so `T2` branch `media` is discoverable while `T0`-only responses are
//! never wrapped in `<gap:untrusted>` (Guardrail 4).

use std::sync::Arc;

use gap_core::context::{Principal, RequestContext};
use gap_core::snapshot::{
    BranchDescriptor, FieldCoordinate, OpKind, OperationDescriptor, Snapshot, TrustTier,
};
use gap_mcp::inbound::{ElementRef, FacadeConfig, Visibility as McpVisibility};
use gap_ql::Visibility as GapQlVisibility;
use gap_sec::authz::{AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind, ResourceAttributes};

use crate::gap_gateway::caller_ctx::omni_tenant_id;

/// Canonical compiled Cedar policy source bundled with Omni Music.
pub const OMNI_CEDAR_POLICIES: &str = include_str!("../../policies/omni_music.cedar");

/// Canonical Omni Music Cedar schema extending GAP's `DEFAULT_CEDAR_SCHEMA` with
/// optional `OPS-056` transport provenance attributes (`transport_origin`, `transport_uid`,
/// `transport_fingerprint`) on `Principal`.
#[must_use]
pub fn omni_cedar_schema() -> String {
    gap_sec::authz::DEFAULT_CEDAR_SCHEMA.replace(
        "scopes: Set<String>",
        "scopes: Set<String>,\n    transport_origin?: String,\n    transport_uid?: Long,\n    transport_fingerprint?: String",
    )
}

/// Auto-approve policy source allowing verified Human `"write"` callers to run low/medium-risk
/// (`riskScore < 100`) mutations directly without blocking on `ApprovalGate`, and allowing
/// Human `"playback"` / `"guest:room"` callers to insert room stream tracks (`media.insertStreamTrack`)
/// without blocking on `ApprovalGate`, while autonomous Agents and high-risk mutations
/// (`riskScore >= 100`) remain subject to `ApprovalGate` confirmation.
pub const OMNI_AUTO_APPROVE_POLICIES: &str = r#"
@id("permit-human-direct-write")
permit (
    principal,
    action == Action::"Mutate",
    resource
) when {
    principal.kind == "human"
        && principal.scopes.contains("write")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && context.riskScore < 100
};

@id("permit-human-playback-stream-insert")
permit (
    principal,
    action == Action::"Mutate",
    resource
) when {
    principal.kind == "human"
        && principal.scopes.contains("playback")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.branch == "media"
        && (resource.id == "media.insertStreamTrack" || resource.id == "insertStreamTrack")
        && context.riskScore < 100
};

@id("permit-human-guest-room-stream-insert")
permit (
    principal,
    action == Action::"Mutate",
    resource
) when {
    principal.kind == "human"
        && principal.scopes.contains("guest:room")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.branch == "media"
        && (resource.id == "media.insertStreamTrack" || resource.id == "insertStreamTrack")
        && context.riskScore < 100
};
"#;

/// Canonical [`gap_mcp::inbound::FacadeConfig`] for Omni Music: `spotlight = true`,
/// `spotlight_t1 = false`. Because `T0` branches are never spotlighted, `T0`-only responses pass
/// through unwrapped while `T2` (`media`) responses receive `<gap:untrusted>` delimiters.
#[must_use]
pub fn omni_mcp_facade_config(allowed_origins: Vec<String>) -> FacadeConfig {
    FacadeConfig {
        spotlight: true,
        spotlight_t1: false,
        allowed_origins,
        server_name: "omni-music-gap".to_owned(),
        ..Default::default()
    }
}

/// Cedar-backed visibility evaluator implementing both [`gap_ql::Visibility`] and
/// [`gap_mcp::inbound::Visibility`].
#[derive(Debug, Clone)]
pub struct OmniVisibility {
    policy: Arc<CompiledPolicySet>,
    snapshot: Arc<Snapshot>,
    principal: Principal,
    authz_context: AuthzContext,
}

impl OmniVisibility {
    /// Builds a visibility evaluator bound to a pinned `snapshot`, `principal`, and `policy`.
    #[must_use]
    pub fn new(
        policy: Arc<CompiledPolicySet>,
        snapshot: Arc<Snapshot>,
        principal: Principal,
        authz_context: AuthzContext,
    ) -> Self {
        Self {
            policy,
            snapshot,
            principal,
            authz_context,
        }
    }

    fn allows_discover(&self, resource: &ResourceAttributes) -> bool {
        self.policy
            .evaluate_single(&self.principal, AuthzAction::Discover, resource, &self.authz_context)
            .decision
            == DecisionKind::Allow
    }

    fn branch_for_type(&self, type_name: &str) -> Option<&BranchDescriptor> {
        for (coord, uid) in self.snapshot.ownership.iter() {
            if coord.type_name == type_name {
                if let Some(branch) = self.snapshot.branches.get(uid) {
                    return Some(branch.as_ref());
                }
            }
        }
        self.snapshot
            .branches
            .values()
            .find(|b| {
                let prefix = format!("{}_", b.id.as_str());
                type_name.starts_with(&prefix)
            })
            .map(AsRef::as_ref)
    }

    fn find_op<'a>(
        branch: &'a BranchDescriptor,
        parent_type: &str,
        field_name: &str,
    ) -> Option<&'a OperationDescriptor> {
        let target_kind = match parent_type {
            "Mutation" => Some(OpKind::Mutation),
            "Subscription" => Some(OpKind::Subscription),
            "Query" => Some(OpKind::Query),
            _ => None,
        };
        branch
            .operations
            .iter()
            .find(|op| op.id.name() == field_name && target_kind.is_none_or(|k| op.kind == k))
            .map(|v| &**v)
    }

    fn resource_for_root_field(
        &self,
        parent_type: &str,
        field_name: &str,
        explicit_branch: Option<&BranchDescriptor>,
    ) -> Option<ResourceAttributes> {
        let coord = FieldCoordinate::new(parent_type, field_name);
        let branch = explicit_branch
            .or_else(|| {
                self.snapshot
                    .ownership
                    .owner(&coord)
                    .and_then(|uid| self.snapshot.branches.get(&uid).map(AsRef::as_ref))
            })
            .or_else(|| self.branch_for_type(parent_type));

        let branch = branch?;
        let op = Self::find_op(branch, parent_type, field_name);
        let side_effect = op.map_or(gap_core::snapshot::SideEffectLevel::None, |o| {
            o.side_effect.level
        });
        let op_id = op.map_or_else(
            || format!("{}.{field_name}", branch.id.as_str()),
            |o| o.id.as_str().to_owned(),
        );
        let classification = classification_for_operation(&op_id, field_name).to_owned();

        let mut res = ResourceAttributes::operation(
            op_id,
            omni_tenant_id(),
            branch.id.as_str(),
            branch.trust,
            side_effect,
        );
        res.status = branch.status;
        res.classification = classification;
        if let Some(o) = op {
            res.group = o.group.as_str().to_owned();
        }
        Some(res)
    }
}

impl GapQlVisibility for OmniVisibility {
    fn can_see_type(&self, type_name: &str) -> bool {
        if is_builtin_type_name(type_name) {
            return true;
        }
        let Some(branch) = self.branch_for_type(type_name) else {
            return true;
        };
        let mut res = ResourceAttributes::operation(
            type_name,
            omni_tenant_id(),
            branch.id.as_str(),
            branch.trust,
            gap_core::snapshot::SideEffectLevel::None,
        );
        res.status = branch.status;
        self.allows_discover(&res)
    }

    fn can_see_field(&self, parent_type: &str, field_name: &str) -> bool {
        if is_builtin_root_field(parent_type, field_name) || field_name.starts_with("__") {
            return true;
        }
        let Some(res) = self.resource_for_root_field(parent_type, field_name, None) else {
            return !matches!(parent_type, "Query" | "Mutation" | "Subscription");
        };
        self.allows_discover(&res)
    }

    fn has_admin_schema(&self) -> bool {
        self.principal.scopes.contains("host:desktop")
    }
}

/// Stateless [`gap_mcp::inbound::Visibility`] adapter evaluating `OMNI_CEDAR_POLICIES` for each
/// `RequestContext` without requiring pre-bound principal state.
#[derive(Debug, Clone)]
pub struct OmniMcpVisibility {
    policy: Arc<CompiledPolicySet>,
}

impl OmniMcpVisibility {
    /// Creates a principal-scoped MCP visibility evaluator from compiled Cedar policies.
    #[must_use]
    pub fn new(policy: Arc<CompiledPolicySet>) -> Self {
        Self { policy }
    }
}

impl McpVisibility for OmniMcpVisibility {
    fn visible(&self, ctx: &RequestContext, element: ElementRef<'_>) -> bool {
        let risk_score = crate::gap_gateway::caller_ctx::caller_ctx_from_request(ctx).taint_risk_score;
        let authz_ctx = AuthzContext::from_request(ctx, 0, risk_score);
        let evaluator = OmniVisibility::new(
            Arc::clone(&self.policy),
            Arc::clone(&ctx.snapshot),
            ctx.principal.clone(),
            authz_ctx,
        );

        match element {
            ElementRef::Branch(branch) => {
                let mut res = ResourceAttributes::operation(
                    branch.id.as_str(),
                    omni_tenant_id(),
                    branch.id.as_str(),
                    branch.trust,
                    gap_core::snapshot::SideEffectLevel::None,
                );
                res.status = branch.status;
                evaluator.allows_discover(&res)
            }
            ElementRef::Type { name, branch } => match branch {
                Some(b) => {
                    let mut res = ResourceAttributes::operation(
                        name,
                        omni_tenant_id(),
                        b.id.as_str(),
                        b.trust,
                        gap_core::snapshot::SideEffectLevel::None,
                    );
                    res.status = b.status;
                    evaluator.allows_discover(&res)
                }
                None => evaluator.can_see_type(name),
            },
            ElementRef::Field {
                type_name,
                field_name,
                branch,
            } => {
                if let Some(res) = evaluator.resource_for_root_field(type_name, field_name, branch) {
                    evaluator.allows_discover(&res)
                } else {
                    evaluator.can_see_field(type_name, field_name)
                }
            }
            ElementRef::Operation(op_info) => {
                let branch = evaluator
                    .snapshot
                    .branches
                    .values()
                    .find(|b| {
                        let prefix = format!("{}.", b.id.as_str());
                        op_info.name.starts_with(&prefix)
                    })
                    .map(AsRef::as_ref);
                let branch_id = branch.map_or("library", |b| b.id.as_str());
                let trust = branch.map_or(TrustTier::T0, |b| b.trust);
                let status = branch.map_or(gap_core::snapshot::BranchStatus::Active, |b| b.status);
                let mut res = ResourceAttributes::operation(
                    &op_info.name,
                    omni_tenant_id(),
                    branch_id,
                    trust,
                    op_info.side_effect,
                );
                res.status = status;
                res.classification = classification_for_operation(&op_info.name, &op_info.name).to_owned();
                evaluator.allows_discover(&res)
            }
        }
    }

    fn is_principal_scoped(&self) -> bool {
        true
    }
}

/// Returns `"host:desktop"` classification for operations strictly reserved for the local desktop host.
#[must_use]
pub fn classification_for_operation(op_id: &str, field_name: &str) -> &'static str {
    let bare = op_id
        .split_once('.')
        .map_or(field_name, |(_, right)| right);
    match bare {
        "scanFolder"
        | "scan_folder"
        | "importFiles"
        | "import_files"
        | "deleteTrack"
        | "delete_track"
        | "fixMetadata"
        | "fix_metadata"
        | "removeLibraryFolder"
        | "remove_library_folder"
        | "convertStreamToDownload"
        | "convert_stream_to_download"
        | "processDownloadFollowup"
        | "process_download_followup"
        | "resolveStreamMatches"
        | "resolve_stream_matches"
        | "prefetchStream"
        | "prefetch_stream"
        | "setApiKey"
        | "set_api_key"
        | "hasApiKey"
        | "has_api_key"
        | "clearApiKey"
        | "clear_api_key"
        | "streamYoutubeSearch"
        | "stream_youtube_search"
        | "setMiniPlayer"
        | "set_mini_player"
        | "installSiriShortcut"
        | "install_siri_shortcut"
        | "getPendingDeepLink"
        | "get_pending_deep_link"
        | "updateOsMetadata"
        | "update_os_metadata"
        | "updateOsPlaybackState"
        | "update_os_playback_state"
        | "openWebUi"
        | "open_web_ui"
        | "getServerInfo"
        | "get_server_info"
        | "setLanAccess"
        | "set_lan_access"
        | "setGuestAccess"
        | "set_guest_access"
        | "rotateGuestToken"
        | "rotate_guest_token"
        | "audioPlay"
        | "audio_play"
        | "audioPause"
        | "audio_pause"
        | "audioResume"
        | "audio_resume"
        | "audioSeek"
        | "audio_seek"
        | "audioSetVolume"
        | "audio_set_volume"
        | "audioSetEqBand"
        | "audio_set_eq_band"
        | "audioSwitchSource"
        | "audio_switch_source"
        | "fingerprintStream"
        | "fingerprint_stream"
        | "shazamRecognize"
        | "shazam_recognize"
        | "shazamStop"
        | "shazam_stop"
        | "alignLyricsWithAi"
        | "align_lyrics_with_ai"
        | "listPairedDevicesCmd"
        | "list_paired_devices_cmd"
        | "startPairingCmd"
        | "start_pairing_cmd"
        | "getSystemOneStatus"
        | "get_system_one_status"
        | "setSystemOneEnabled"
        | "set_system_one_enabled"
        | "getFederationStatus"
        | "get_federation_status"
        | "setFederationInboundEnabled"
        | "set_federation_inbound_enabled"
        | "rotateFederationPeerToken"
        | "rotate_federation_peer_token" => "host:desktop",
        _ => "normal",
    }
}

fn is_builtin_type_name(name: &str) -> bool {
    name.starts_with("__")
        || matches!(
            name,
            "Query"
                | "Mutation"
                | "Subscription"
                | "Int"
                | "Float"
                | "String"
                | "Boolean"
                | "ID"
                | "JSON"
                | "DateTime"
        )
        || gap_core::ids::RESERVED_BUILTIN_TYPES.contains(&name)
}

fn is_builtin_root_field(parent_type: &str, field_name: &str) -> bool {
    matches!(parent_type, "Query" | "Mutation" | "Subscription")
        && (field_name == "gap" || field_name.starts_with("__"))
}
