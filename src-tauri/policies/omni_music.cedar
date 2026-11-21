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
        && !(principal.id == "agent:desktop"
            && (resource.id == "library.deleteTrack" || resource.id == "deleteTrack"))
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

// 4a. Read scope (Queries): permit Discover, Execute, Traverse for non-mutating read queries
//     across T0/T1 and the read-only T2 queries (`searchYoutube`, `youtubeMix`, `fetchLyrics`,
//     `webSearch`, `imageSearch`, `searchHeadphoneEq`).
//     Explicitly excludes playback-tier queries (`sync.getPlaybackState`, `audio.audioStop`)
//     and non-read T2 ops (`media.insertStreamTrack`, `media.downloadYoutube`).
@id("permit-omni-read")
permit (
    principal,
    action in [Action::"Discover", Action::"Execute", Action::"Traverse"],
    resource
) when {
    principal.scopes.contains("read")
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
                || resource.id in [
                    "media.searchYoutube",
                    "searchYoutube",
                    "media.youtubeMix",
                    "youtubeMix",
                    "media.fetchLyrics",
                    "fetchLyrics",
                    "media.webSearch",
                    "webSearch",
                    "media.imageSearch",
                    "imageSearch",
                    "media.searchHeadphoneEq",
                    "searchHeadphoneEq"
                ]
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
    principal.scopes.contains("read")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && resource.classification != "host:desktop"
        && resource.id in [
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
        ]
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
    principal.scopes.contains("playback")
        && principal.tenant == "omni-music"
        && resource.tenant == "omni-music"
        && resource.status == "ACTIVE"
        && resource.classification != "host:desktop"
        && (
            resource.branch == "sync"
                || resource.id in ["audio.audioStop", "audioStop"]
                || resource.id in ["media.insertStreamTrack", "insertStreamTrack"]
                || (
                    resource.branch == "rooms"
                        && !(resource.id in [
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
                        ])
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
    principal.scopes.contains("write")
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
                || resource.id in [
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
                    "clientSleepTimer"
                ]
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
    (principal.kind == "agent" || principal.kind == "AGENT")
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

// 13. Room guests cannot inspect, submit, cancel, or decide durable system tasks.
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
        )
};
