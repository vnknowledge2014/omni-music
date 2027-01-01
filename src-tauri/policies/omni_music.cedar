// Omni Music Cedar authorization policy (GAP 0.1.0-rc.1 subset grammar).
// Posture: default deny; forbid always overrides permit.
// Single-tenant boundary: "omni-music" (`OMNI_TENANT`).
// four_eyes = false for single-owner desktop/admin confirmations.

// 1. Strict single-tenant isolation ("omni-music").
@id("forbid-non-omni-tenant")
forbid (
    principal,
    action,
    resource
) when {
    principal.tenant != "omni-music"
        || resource.tenant != "omni-music"
        || principal.tenant != resource.tenant
};

// 2. Host-desktop gate: commands/resources classified as "host:desktop" require `"host:desktop"` scope.
//    Only `agent:desktop` is permitted to propose `library.deleteTrack`, which then pauses at
//    Rule 11 (`ApprovalGate` -> `ErrorCode::ApprovalRequired`) for desktop human confirmation.
@id("forbid-non-desktop-host-resource")
forbid (
    principal,
    action,
    resource
) when {
    resource.classification == "host:desktop"
        && !(principal.scopes.contains("host:desktop"))
        && !(
            principal.id == "agent:desktop"
                && (principal.kind == "agent" || principal.kind == "AGENT")
                && (resource.id == "library.deleteTrack" || resource.id == "deleteTrack")
        )
};

// 3. Untrusted external T2 gate: ONLY branch `media` is discoverable/executable; all other T2 branches are denied.
@id("forbid-untrusted-non-media-t2")
forbid (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Traverse", Action::"Mutate"],
    resource
) when {
    resource.trust == "T2"
        && resource.branch != "media"
};

// 4a. Read scope (Queries & Read Subscriptions): permit Discover, Execute, Traverse for non-mutating
//     read ops across T0/T1 and read-only T2 media ops (`searchYoutube`, `youtubeMix`, `fetchLyrics`,
//     `webSearch`, `imageSearch`, `searchHeadphoneEq`, `downloadProgress`).
//     Explicitly excludes playback-tier queries (`sync.getPlaybackState`, `audio.audioStop`)
//     and non-read T2 ops (`media.insertStreamTrack`, `media.downloadYoutube`).
@id("permit-omni-read")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Traverse"],
    resource
) when {
    principal.kind != "service"
        && principal.kind != "SERVICE"
        && principal.scopes.contains("read")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && resource.classification != "host:desktop"
        && (resource.trust != "T2" || resource.branch == "media")
        && (
            (resource.sideEffect == "NONE"
                && resource.id != "sync.getPlaybackState"
                && resource.id != "getPlaybackState"
                && resource.id != "audio.audioStop"
                && resource.id != "audioStop")
                || [
                    "media.searchYoutube",
                    "searchYoutube",
                    "media.youtubeMix",
                    "youtubeMix",
                    "media.youtubePlaylist",
                    "youtubePlaylist",
                    "media.fetchLyrics",
                    "fetchLyrics",
                    "media.webSearch",
                    "webSearch",
                    "media.imageSearch",
                    "imageSearch",
                    "media.searchHeadphoneEq",
                    "searchHeadphoneEq",
                    "media.downloadProgress",
                    "downloadProgress"
                ].contains(resource.id)
        )
        && context.riskScore < 80
};

// 4b. Read scope (Read-tier Mutations): matches `server.rs::required_permission_for_command == "read"`
//     for collaborative room participation (`roomJoin`, `roomLeave`, `roomHeartbeat`, `roomPlaybackReady`,
//     `roomRequestAdd`, `roomRequestVote`, `roomRequestRemove`, `roomReport`) and `librarian.agentChat`.
@id("permit-omni-read-mutations")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Mutate"],
    resource
) when {
    principal.kind != "service"
        && principal.kind != "SERVICE"
        && principal.scopes.contains("read")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && resource.classification != "host:desktop"
        && [
            "rooms.roomJoin",
            "roomJoin",
            "rooms.roomLeave",
            "roomLeave",
            "rooms.roomHeartbeat",
            "roomHeartbeat",
            "rooms.roomPlaybackReady",
            "roomPlaybackReady",
            "rooms.roomRequestAdd",
            "roomRequestAdd",
            "rooms.roomRequestVote",
            "roomRequestVote",
            "rooms.roomRequestRemove",
            "roomRequestRemove",
            "rooms.roomReport",
            "roomReport",
            "librarian.agentChat",
            "agentChat"
        ].contains(resource.id)
        && context.riskScore < 80
};

// 5. Playback scope: permit sync, non-desktop audio, media.insertStreamTrack, and playback-tier room
//    operations (explicitly excluding the 6 write-only room admin mutations: `roomCreate`,
//    `roomUpdate`, `roomDelete`, `roomKick`, `roomSetRole`, `roomSaveAsPlaylist`).
@id("permit-omni-playback")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Mutate", Action::"SubmitTask", Action::"CancelTask"],
    resource
) when {
    principal.kind != "service"
        && principal.kind != "SERVICE"
        && principal.scopes.contains("playback")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && resource.classification != "host:desktop"
        && (
            resource.branch == "sync"
                || ["audio.audioStop", "audioStop"].contains(resource.id)
                || ["media.insertStreamTrack", "insertStreamTrack"].contains(resource.id)
                || (
                    resource.branch == "rooms"
                        && !([
                            "rooms.roomCreate",
                            "roomCreate",
                            "rooms.roomUpdate",
                            "roomUpdate",
                            "rooms.roomDelete",
                            "roomDelete",
                            "rooms.roomKick",
                            "roomKick",
                            "rooms.roomSetRole",
                            "roomSetRole",
                            "rooms.roomSaveAsPlaylist",
                            "roomSaveAsPlaylist"
                        ].contains(resource.id))
                )
        )
};

// 6. Write scope: permit all non-host:desktop HTTP-exposed & agent write operations
//    (including `media.downloadYoutube` on T2 branch `media`, excluding other T2 branches).
@id("permit-omni-write")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Traverse", Action::"Mutate", Action::"SubmitTask", Action::"CancelTask"],
    resource
) when {
    principal.kind != "service"
        && principal.kind != "SERVICE"
        && principal.scopes.contains("write")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && (resource.trust != "T2" || resource.branch == "media")
};

// 7. Host desktop scope: full single-owner host privileges (including host:desktop operations, schema/ingest, approvals).
@id("permit-omni-host-desktop")
permit (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Traverse",
        Action::"Mutate",
        Action::"SubmitTask",
        Action::"DecideApproval",
        Action::"CancelTask",
        Action::"ProposeSource",
        Action::"DecideProposal",
        Action::"AdminSchema",
        Action::"AdminIngest",
        Action::"AdminPolicy"
    ],
    resource
) when {
    principal.scopes.contains("host:desktop")
        && principal.kind == "human"
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
};

// 8. Task / Approval decision scope (`tasks:decide`) for Human operators (`four_eyes = false` single-owner approval).
@id("permit-omni-tasks-decide")
permit (
    principal,
    action in [Action::"DecideApproval", Action::"SubmitTask", Action::"CancelTask"],
    resource
) when {
    principal.scopes.contains("tasks:decide")
        && principal.kind == "human"
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
};

// 9. Cafe Guest Room scope (`guest:room`): permit room participation/requests/votes + guest track insertion,
//    own session delete, and self-targeted client SSE UI/queue/playback/sleep actions.
@id("permit-omni-guest-room")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Mutate"],
    resource
) when {
    principal.scopes.contains("guest:room")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && resource.classification != "host:desktop"
        && (
            (
                resource.branch == "rooms"
                    && resource.id != "rooms.roomSaveAsPlaylist"
                    && resource.id != "roomSaveAsPlaylist"
            )
                || [
                    "media.insertStreamTrack",
                    "insertStreamTrack",
                    "librarian.deleteChatSession",
                    "deleteChatSession",
                    "sync.clientPlaybackAction",
                    "clientPlaybackAction",
                    "sync.clientQueueAction",
                    "clientQueueAction",
                    "sync.clientNavigateUi",
                    "clientNavigateUi",
                    "sync.clientSleepTimer",
                    "clientSleepTimer",
                    "sync.clientRoomAction",
                    "clientRoomAction"
                ].contains(resource.id)
        )
};

// 10. Explicitly block autonomous agents from deciding approvals or escalating host privileges.
@id("forbid-agent-self-approval-decision")
forbid (
    principal,
    action in [Action::"DecideApproval", Action::"AdminPolicy", Action::"AdminImpersonate", Action::"AdminSchema"],
    resource
) when {
    principal.kind == "agent" || principal.kind == "AGENT"
};

// 11. Agent ApprovalGate boundary (four_eyes = false):
// Exact policy ID matched by `gap_exec::mutate::MutationPipeline::execute` (`pipeline.rs:294`).
// When an autonomous agent invokes destructive mutations (`deleteTrack`, `deleteTrackPermanently`,
// `clearAgentMemories`) or any `IRREVERSIBLE`/`UNKNOWN` mutation without a verified Ed25519 `ApprovalProof`
// (`context.approved == false`), defer to `ApprovalGate` (`TaskStatus::InputRequired`).
@id("forbid-mutate-irreversible-or-unknown-unapproved")
forbid (
    principal,
    action == Action::"Mutate",
    resource
) when {
    (
        principal.kind == "agent"
            || principal.kind == "AGENT"
            || principal.kind == "service"
            || principal.kind == "SERVICE"
    )
        && (
            resource.sideEffect == "IRREVERSIBLE"
                || resource.sideEffect == "UNKNOWN"
                || resource.id == "library.deleteTrack"
                || resource.id == "library.deleteTrackPermanently"
                || resource.id == "librarian.clearAgentMemories"
                || resource.id == "deleteTrack"
                || resource.id == "deleteTrackPermanently"
                || resource.id == "clearAgentMemories"
        )
        && !(context.approved)
};

// 12. Rule-of-Two high-risk unapproved mutation barrier (`riskScore >= 100`).
@id("forbid-mutate-rule-of-two-high-risk")
forbid (
    principal,
    action == Action::"Mutate",
    resource
) when {
    context.riskScore >= 100
        && !(context.approved)
};

// 12b. Rule-of-Two tainted-dataflow barrier for autonomous agents & federated services (`A -> C`).
@id("forbid-mutate-tainted-dataflow")
forbid (
    principal,
    action == Action::"Mutate",
    resource
) when {
    (
        principal.kind == "agent"
            || principal.kind == "AGENT"
            || principal.kind == "service"
            || principal.kind == "SERVICE"
    )
        && context.taintedDataflow
        && !(context.approved)
};

// 13. Room guests cannot inspect, submit, cancel, decide durable system tasks, or query `gap.decide`.
@id("forbid-guest-system-tasks")
forbid (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"SubmitTask",
        Action::"CancelTask",
        Action::"DecideApproval"
    ],
    resource
) when {
    principal.scopes.contains("guest:room")
        && !(principal.scopes.contains("write"))
        && !(principal.scopes.contains("host:desktop"))
        && (
            resource.id == "gap.task"
                || resource.id == "gap.tasks"
                || resource.id == "gap.submitTask"
                || resource.id == "gap.cancelTask"
                || resource.id == "gap.decideApproval"
                || resource.id == "gap.decide"
        )
};

// 14. Federated peer service admission (`principal.kind == "service"`):
//     Enforce tenant isolation, active non-host:desktop boundaries, media-only T2, scope gating
//     (`read` / `playback` / `write`), and riskScore < 100 (or pre-approved non-host:desktop Mutate).
@id("permit-omni-service-peer-read")
permit (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Traverse"
    ],
    resource
) when {
    (principal.kind == "service" || principal.kind == "SERVICE")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.classification != "host:desktop"
        && resource.status == "ACTIVE"
        && (resource.trust != "T2" || resource.branch == "media")
        && principal.scopes.contains("read")
        && !(principal.scopes.contains("write"))
        && (
            (resource.sideEffect == "NONE"
                && resource.id != "sync.getPlaybackState"
                && resource.id != "getPlaybackState"
                && resource.id != "audio.audioStop"
                && resource.id != "audioStop")
                || [
                    "media.searchYoutube",
                    "searchYoutube",
                    "media.youtubeMix",
                    "youtubeMix",
                    "media.youtubePlaylist",
                    "youtubePlaylist",
                    "media.fetchLyrics",
                    "fetchLyrics",
                    "media.webSearch",
                    "webSearch",
                    "media.imageSearch",
                    "imageSearch",
                    "media.searchHeadphoneEq",
                    "searchHeadphoneEq",
                    "media.downloadProgress",
                    "downloadProgress"
                ].contains(resource.id)
        )
        && context.riskScore < 100
};

@id("permit-omni-service-peer-read-mutations")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Mutate"],
    resource
) when {
    (principal.kind == "service" || principal.kind == "SERVICE")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.classification != "host:desktop"
        && resource.status == "ACTIVE"
        && (resource.trust != "T2" || resource.branch == "media")
        && principal.scopes.contains("read")
        && !(principal.scopes.contains("write"))
        && [
            "rooms.roomJoin",
            "roomJoin",
            "rooms.roomLeave",
            "roomLeave",
            "rooms.roomHeartbeat",
            "roomHeartbeat",
            "rooms.roomPlaybackReady",
            "roomPlaybackReady",
            "rooms.roomRequestAdd",
            "roomRequestAdd",
            "rooms.roomRequestVote",
            "roomRequestVote",
            "rooms.roomRequestRemove",
            "roomRequestRemove",
            "rooms.roomReport",
            "roomReport",
            "librarian.agentChat",
            "agentChat"
        ].contains(resource.id)
        && context.riskScore < 100
};

@id("permit-omni-service-peer-playback")
permit (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Mutate",
        Action::"SubmitTask",
        Action::"CancelTask"
    ],
    resource
) when {
    (principal.kind == "service" || principal.kind == "SERVICE")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.classification != "host:desktop"
        && resource.status == "ACTIVE"
        && (resource.trust != "T2" || resource.branch == "media")
        && principal.scopes.contains("playback")
        && !(principal.scopes.contains("write"))
        && (
            resource.branch == "sync"
                || ["audio.audioStop", "audioStop"].contains(resource.id)
                || ["media.insertStreamTrack", "insertStreamTrack"].contains(resource.id)
                || (
                    resource.branch == "rooms"
                        && !([
                            "rooms.roomCreate",
                            "roomCreate",
                            "rooms.roomUpdate",
                            "roomUpdate",
                            "rooms.roomDelete",
                            "roomDelete",
                            "rooms.roomKick",
                            "roomKick",
                            "rooms.roomSetRole",
                            "roomSetRole",
                            "rooms.roomSaveAsPlaylist",
                            "roomSaveAsPlaylist"
                        ].contains(resource.id))
                )
        )
        && context.riskScore < 100
};

@id("permit-omni-service-peer-write")
permit (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Traverse",
        Action::"Mutate",
        Action::"SubmitTask",
        Action::"CancelTask"
    ],
    resource
) when {
    (principal.kind == "service" || principal.kind == "SERVICE")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.classification != "host:desktop"
        && resource.status == "ACTIVE"
        && (resource.trust != "T2" || resource.branch == "media")
        && principal.scopes.contains("write")
        && context.riskScore < 100
};

@id("permit-omni-service-peer-approved-mutate")
permit (
    principal,
    action == Action::"Mutate",
    resource
) when {
    (principal.kind == "service" || principal.kind == "SERVICE")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.classification != "host:desktop"
        && resource.status == "ACTIVE"
        && (resource.trust != "T2" || resource.branch == "media")
        && context.approved
        && (
            principal.scopes.contains("write")
                || (
                    principal.scopes.contains("playback")
                        && (
                            resource.branch == "sync"
                                || ["audio.audioStop", "audioStop"].contains(resource.id)
                                || ["media.insertStreamTrack", "insertStreamTrack"].contains(resource.id)
                                || (
                                    resource.branch == "rooms"
                                        && !([
                                            "rooms.roomCreate",
                                            "roomCreate",
                                            "rooms.roomUpdate",
                                            "roomUpdate",
                                            "rooms.roomDelete",
                                            "roomDelete",
                                            "rooms.roomKick",
                                            "roomKick",
                                            "rooms.roomSetRole",
                                            "roomSetRole",
                                            "rooms.roomSaveAsPlaylist",
                                            "roomSaveAsPlaylist"
                                        ].contains(resource.id))
                                )
                        )
                )
        )
};

// 15. Federated peer service hard boundaries:
//     Forbid DecideApproval, host/schema/policy admin actions, host:desktop resources,
//     and unapproved IRREVERSIBLE/UNKNOWN mutations.
@id("forbid-service-host-admin")
forbid (
    principal,
    action in [
        Action::"DecideApproval",
        Action::"AdminPolicy",
        Action::"AdminImpersonate",
        Action::"AdminSchema",
        Action::"AdminIngest",
        Action::"ProposeSource",
        Action::"DecideProposal"
    ],
    resource
) when {
    principal.kind == "service" || principal.kind == "SERVICE"
};

@id("forbid-service-host-desktop")
forbid (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Traverse",
        Action::"Mutate",
        Action::"SubmitTask",
        Action::"CancelTask"
    ],
    resource
) when {
    (principal.kind == "service" || principal.kind == "SERVICE")
        && resource.classification == "host:desktop"
};

// 16. Defense-in-depth OPS-056 transport provenance barrier: network HTTP and offline LAN PQC
//     origins can never access host:desktop resources regardless of local scope/principal claims.
@id("forbid-host-desktop-over-network-origin")
forbid (
    principal,
    action in [
        Action::"Discover",
        Action::"Execute",
        Action::"Traverse",
        Action::"Mutate",
        Action::"SubmitTask",
        Action::"CancelTask"
    ],
    resource
) when {
    resource.classification == "host:desktop"
        && principal has transport_origin
        && (
            principal.transport_origin == "http_server"
                || principal.transport_origin == "offline_lan_pqc"
        )
};
