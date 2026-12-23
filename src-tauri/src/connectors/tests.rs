//! Comprehensive Milestone 3 integration, batching, Saga, @join, and RBAC parity tests
//! covering all 7 domain connectors (94 EXPOSED + 41 DESKTOP_ONLY + 9 Agent-only + 4 Subscriptions = 148 ops).
//!
//! Uses strictly isolated `tempfile::TempDir` storage (`OmniRuntimeHandles::for_test`) and
//! `OMNI_DISABLE_KEYCHAIN=1`; NEVER reads or mutates the user desktop `library.db`.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use gap_core::clock::SystemClock;
use gap_core::context::RequestContext;
use gap_core::error::{ErrorCode, GapError};
use gap_core::snapshot::{OpKind, SideEffectLevel, TrustTier};
use gap_core::traits::{DiscoveryRequest, DiscoveryService, GraphqlEngine, GraphqlRequest};
use gap_exec::saga::{SagaOutcome, SagaStep};
use gap_ngc_sdk::connector::{CallScope, Connector};
use gap_proto::ngc::v1::{
    CancelTaskRequest, GetTaskRequest, StartTaskRequest, TaskState, WatchTaskRequest,
};
use gap_sec::authz::{
    AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind,
    ResourceAttributes,
};
use crate::gap_gateway::visibility::omni_cedar_schema;
use gap_store::tasks::TaskStatus as StoreTaskStatus;
use gap_store::types::{Caller as StoreCaller, Direction, TraverseQuery, TraverseStrategy};
use gap_store::ContextStore;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::media::MediaConnector;
use super::OmniRuntimeHandles;
use crate::db;
use crate::gap_gateway::{
    OMNI_CEDAR_POLICIES, OmniCallerCtx, OmniGapEngine, OmniGapStores, classification_for_operation,
    omni_tenant_id,
};
use crate::server::{EXPOSED_COMMANDS, is_exposed, is_guest_command_allowed, required_permission_for_command};

const DESKTOP_ONLY_COMMANDS_SPEC: &[&str] = &[
    "scan_folder",
    "import_files",
    "delete_track",
    "fix_metadata",
    "remove_library_folder",
    "convert_stream_to_download",
    "process_download_followup",
    "resolve_stream_matches",
    "prefetch_stream",
    "set_api_key",
    "has_api_key",
    "clear_api_key",
    "stream_youtube_search",
    "set_mini_player",
    "install_siri_shortcut",
    "get_pending_deep_link",
    "update_os_metadata",
    "update_os_playback_state",
    "open_web_ui",
    "get_server_info",
    "set_lan_access",
    "set_guest_access",
    "rotate_guest_token",
    "audio_play",
    "audio_pause",
    "audio_resume",
    "audio_seek",
    "audio_set_volume",
    "audio_set_eq_band",
    "audio_switch_source",
    "fingerprint_stream",
    "shazam_recognize",
    "shazam_stop",
    "align_lyrics_with_ai",
    "list_paired_devices_cmd",
    "start_pairing_cmd",
    "get_system_one_status",
    "set_system_one_enabled",
    "get_federation_status",
    "set_federation_inbound_enabled",
    "rotate_federation_peer_token",
];

const AGENT_ONLY_OPS: &[(&str, &str)] = &[
    ("sync.clientPlaybackAction", "playback"),
    ("sync.clientQueueAction", "playback"),
    ("sync.clientNavigateUi", "playback"),
    ("sync.clientSleepTimer", "playback"),
    ("sync.clientRoomAction", "playback"),
    ("media.webSearch", "read"),
    ("media.imageSearch", "read"),
    ("media.searchHeadphoneEq", "read"),
    ("librarian.learnReasoning", "write"),
];

const SUBSCRIPTION_OPS: &[(&str, &str)] = &[
    ("library.libraryUpdated", "read"),
    ("sync.playbackStateChanged", "read"),
    ("rooms.roomEvents", "read"),
    ("media.downloadProgress", "read"),
];

fn snake_to_camel(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut upper_next = false;
    for ch in s.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn camel_to_snake(s: &str) -> String {
    let bare = s.split_once('.').map_or(s, |(_, r)| r);
    let mut out = String::with_capacity(bare.len() + 6);
    for (idx, ch) in bare.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

async fn setup_test_engine() -> (TempDir, Arc<OmniRuntimeHandles>, OmniGapEngine) {
    // Never touch real keychain during automated tests.
    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().expect("create TempDir");
    let handles = OmniRuntimeHandles::for_test(dir.path()).expect("init headless runtime");
    let stores = OmniGapStores::open_default(dir.path().join("gap")).expect("open gap stores");
    let engine = OmniGapEngine::build_omni_music_engine(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch OmniGapEngine");
    (dir, handles, engine)
}

fn ip() -> IpAddr {
    "127.0.0.1".parse().unwrap()
}

fn ctx_for(engine: &OmniGapEngine, caller: &OmniCallerCtx, is_agent: bool) -> RequestContext {
    engine.build_request_context(caller, is_agent)
}

async fn gql(engine: &OmniGapEngine, ctx: &RequestContext, query: &str, vars: Option<Value>) -> Value {
    let mut req = GraphqlRequest {
        query: Some(query.to_owned()),
        ..Default::default()
    };
    if let Some(Value::Object(map)) = vars {
        req.variables = map;
    }
    let resp = engine.execute(ctx, req).await;
    assert!(
        resp.errors.is_empty(),
        "unexpected GraphQL errors for `{query}`: {:?}",
        resp.errors
    );
    resp.data.expect("response data missing")
}

async fn gql_err(engine: &OmniGapEngine, ctx: &RequestContext, query: &str, vars: Option<Value>) -> Vec<GapError> {
    let mut req = GraphqlRequest {
        query: Some(query.to_owned()),
        ..Default::default()
    };
    if let Some(Value::Object(map)) = vars {
        req.variables = map;
    }
    let resp = engine.execute(ctx, req).await;
    assert!(
        !resp.errors.is_empty(),
        "expected GraphQL errors for `{query}`, got data={:?}",
        resp.data
    );
    resp.errors
}

fn insert_sample_track(conn: &rusqlite::Connection, id: &str, title: &str, artist: &str, album: &str, path: &str) {
    let track = db::Track {
        id: id.to_owned(),
        title: title.to_owned(),
        artist: artist.to_owned(),
        album: album.to_owned(),
        duration: 180,
        cover_url: String::new(),
        file_path: path.to_owned(),
        is_favorite: false,
        play_count: 0,
        genre: Some("Electronic".to_owned()),
        source_type: db::SourceType::File,
        video_id: None,
        year: Some(2024),
    };
    db::insert_track(conn, &track).expect("insert sample track");
}

fn minimal_mp3_bytes() -> Vec<u8> {
    // Valid MPEG-1 Layer-3 frame (128kbps, 44.1kHz, 417 bytes/frame) repeated 4x so lofty probes cleanly.
    let mut frame = vec![0u8; 417];
    frame[0] = 0xFF;
    frame[1] = 0xFB;
    frame[2] = 0x90;
    frame[3] = 0x64;
    let mut out = Vec::with_capacity(417 * 4);
    for _ in 0..4 {
        out.extend_from_slice(&frame);
    }
    out
}

#[tokio::test]
async fn m3_139_operation_parity_snapshot_and_multilingual_discovery() {
    let (_dir, _handles, engine) = setup_test_engine().await;
    let snap = engine.pin_snapshot();

    assert_eq!(snap.branches.len(), 7, "must expose exactly 7 branches");
    let branch_names: BTreeMap<String, TrustTier> = snap
        .branches
        .values()
        .map(|b| (b.id.as_str().to_owned(), b.trust))
        .collect();
    assert_eq!(branch_names.get("library"), Some(&TrustTier::T0));
    assert_eq!(branch_names.get("audio"), Some(&TrustTier::T0));
    assert_eq!(branch_names.get("sync"), Some(&TrustTier::T0));
    assert_eq!(branch_names.get("rooms"), Some(&TrustTier::T0));
    assert_eq!(branch_names.get("media"), Some(&TrustTier::T2));
    assert_eq!(branch_names.get("librarian"), Some(&TrustTier::T0));
    assert_eq!(branch_names.get("system"), Some(&TrustTier::T0));

    let all_ops: Vec<(String, gap_core::snapshot::TrustTier, &gap_core::snapshot::BranchDescriptor, &gap_core::snapshot::OperationDescriptor)> = snap
        .branches
        .values()
        .flat_map(|b| b.operations.iter().map(move |op| (op.id.as_str().to_owned(), b.trust, b.as_ref(), op.as_ref())))
        .collect();

    // All 7 branches must advertise idempotency capability = true
    assert_eq!(snap.branches.len(), 7, "expected 7 domain branches");
    for branch in snap.branches.values() {
        assert!(
            branch.capabilities.idempotency,
            "branch `{}` must advertise capabilities.idempotency == true",
            branch.id
        );
    }

    // Exact 148 operations count (94 exposed + 41 desktop + 9 agent + 4 subscriptions)
    assert_eq!(
        all_ops.len(),
        148,
        "expected exactly 148 operations (94 exposed + 41 desktop + 9 agent + 4 subscriptions), got {}",
        all_ops.len()
    );

    let op_by_bare: BTreeMap<String, String> = all_ops
        .iter()
        .map(|(full, _, _, _)| {
            let bare = full
                .split_once('.')
                .map_or(full.as_str(), |(_, r)| r)
                .to_owned();
            (bare, full.clone())
        })
        .collect();

    assert_eq!(EXPOSED_COMMANDS.len(), 94);
    assert_eq!(DESKTOP_ONLY_COMMANDS_SPEC.len(), 41);
    assert_eq!(AGENT_ONLY_OPS.len(), 9);
    assert_eq!(SUBSCRIPTION_OPS.len(), 4);

    // Every EXPOSED command must appear in Snapshot and NOT be host:desktop.
    for cmd in EXPOSED_COMMANDS {
        let camel = snake_to_camel(cmd);
        let full = op_by_bare
            .get(&camel)
            .unwrap_or_else(|| panic!("missing EXPOSED command `{cmd}` (`{camel}`) in snapshot"));
        assert_ne!(
            classification_for_operation(full, &camel),
            "host:desktop",
            "EXPOSED command `{full}` must NOT be host:desktop"
        );
    }

    // Every DESKTOP_ONLY command must appear in Snapshot and BE host:desktop.
    for cmd in DESKTOP_ONLY_COMMANDS_SPEC {
        let camel = snake_to_camel(cmd);
        let full = op_by_bare
            .get(&camel)
            .unwrap_or_else(|| panic!("missing DESKTOP_ONLY command `{cmd}` (`{camel}`) in snapshot"));
        assert_eq!(
            classification_for_operation(full, &camel),
            "host:desktop",
            "DESKTOP_ONLY command `{full}` must be classified host:desktop"
        );
    }

    // Every Agent-only tool must appear in Snapshot under its exact branch.
    for &(full, _tier) in AGENT_ONLY_OPS {
        assert!(
            all_ops.iter().any(|(k, _, _, _)| k == full),
            "missing Agent-only op `{full}` in snapshot"
        );
    }

    // Every Subscription op must appear in Snapshot as OpKind::Subscription under its branch.
    for &(full, _tier) in SUBSCRIPTION_OPS {
        let found = all_ops
            .iter()
            .find(|(k, _, _, _)| k == full)
            .unwrap_or_else(|| panic!("missing Subscription op `{full}` in snapshot"));
        assert_eq!(found.3.kind, OpKind::Subscription, "op `{full}` must have OpKind::Subscription");
    }

    // Check cross-branch JoinEdges are compiled into Snapshot.
    assert!(
        snap.joins.lookup("rooms_RoomPlayback", "track").is_some(),
        "JoinEdge rooms_RoomPlayback.track missing"
    );
    assert!(
        snap.joins.lookup("library_Track", "memories").is_some(),
        "JoinEdge library_Track.memories missing"
    );

    // Multilingual discovery verification (EN / VI / ZH).
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let cases = [
        ("tạo playlist nhạc chill", "library.createPlaylist"),
        ("听歌识曲", "audio.shazamRecognize"),
        ("nhận diện bài hát shazam", "audio.shazamRecognize"),
        ("Tạo phòng nghe nhạc", "rooms.roomCreate"),
        ("download YouTube MP3", "media.downloadYoutube"),
        ("save preference to memory", "librarian.addAgentMemory"),
        ("tạo mã ghép đôi thiết bị", "system.startPairingCmd"),
    ];
    for (intent, expected_op) in cases {
        let res = engine
            .resolve(
                &desktop_ctx,
                DiscoveryRequest {
                    intent: intent.to_owned(),
                    scopes: Vec::new(),
                    top_k: 5,
                },
            )
            .await
            .expect("discovery resolves");
        let ops: Vec<String> = res.candidates.iter().map(|c| c.element_id.clone()).collect();
        assert!(
            ops.iter().any(|o| o == expected_op),
            "intent `{intent}` did not surface `{expected_op}` in top-5: {ops:?}"
        );
    }
}

#[tokio::test]
async fn m3_exhaustive_rbac_matrix_148_x_6_and_approval_gate() {
    let (_dir, _handles, engine) = setup_test_engine().await;
    let snap = engine.pin_snapshot();
    let policy = CompiledPolicySet::compile(&omni_cedar_schema(), &[OMNI_CEDAR_POLICIES])
        .expect("compile Cedar");
    let tenant = omni_tenant_id();

    let desktop = OmniCallerCtx::desktop(ip()).to_principal();
    let admin_web = OmniCallerCtx::admin_web(ip()).to_principal();
    let paired_read = OmniCallerCtx::paired("dev-r", "read", ip()).to_principal();
    let paired_playback = OmniCallerCtx::paired("dev-p", "playback", ip()).to_principal();
    let paired_write = OmniCallerCtx::paired("dev-w", "write", ip()).to_principal();
    let guest = OmniCallerCtx::guest(ip()).to_principal();

    let agent_only_tiers: BTreeMap<&str, &str> = AGENT_ONLY_OPS.iter().copied().collect();
    let subscription_tiers: BTreeMap<&str, &str> = SUBSCRIPTION_OPS.iter().copied().collect();
    let authz_ctx = AuthzContext::minimal(tenant.clone());

    let mut checked_pairs = 0usize;

    for branch in snap.branches.values() {
        for op_entry in &branch.operations {
            let op_str = op_entry.id.as_str();
            let bare_field = op_str.split_once('.').map_or(op_str, |(_, r)| r);
            let trust = branch.trust;
            let classification = classification_for_operation(op_str, bare_field);

            let mut res = ResourceAttributes::operation(
                op_str,
                tenant.clone(),
                branch.id.as_str(),
                trust,
                op_entry.side_effect.level,
            );
            res.classification = classification.to_owned();

            let action = match op_entry.kind {
                OpKind::Query => AuthzAction::Execute,
                OpKind::Mutation => AuthzAction::Mutate,
                _ => AuthzAction::Execute,
            };

            let snake = camel_to_snake(op_str);
            let is_agent_tool = agent_only_tiers.contains_key(op_str);
            let is_subscription_op = op_entry.kind == OpKind::Subscription;
            if is_subscription_op {
                assert!(
                    subscription_tiers.contains_key(op_str),
                    "unexpected subscription op `{op_str}` missing from SUBSCRIPTION_OPS"
                );
            }

            // Ground-truth oracle derived from `server.rs`:
            let callers = [
                ("desktop", &desktop),
                ("admin-web", &admin_web),
                ("paired(read)", &paired_read),
                ("paired(playback)", &paired_playback),
                ("paired(write)", &paired_write),
                ("guest", &guest),
            ];

            for (role_label, principal) in callers {
                let expected_allow = if classification == "host:desktop" {
                    role_label == "desktop"
                } else if is_subscription_op {
                    let _ = subscription_tiers[op_str];
                    true
                } else if is_agent_tool {
                    let tier = agent_only_tiers[op_str];
                    match role_label {
                        "desktop" | "admin-web" | "paired(write)" => true,
                        "paired(playback)" => tier == "read" || tier == "playback",
                        "paired(read)" => tier == "read",
                        "guest" => {
                            tier == "read"
                                || matches!(
                                    op_str,
                                    "sync.clientPlaybackAction"
                                        | "sync.clientQueueAction"
                                        | "sync.clientNavigateUi"
                                        | "sync.clientSleepTimer"
                                        | "sync.clientRoomAction"
                                )
                        }
                        _ => false,
                    }
                } else {
                    assert!(
                        is_exposed(&snake),
                        "non-desktop non-agent op `{op_str}` (`{snake}`) MUST be in EXPOSED_COMMANDS"
                    );
                    let needed = required_permission_for_command(&snake);
                    match role_label {
                        "desktop" | "admin-web" | "paired(write)" => true,
                        "paired(playback)" => needed == "read" || needed == "playback",
                        "paired(read)" => needed == "read",
                        "guest" => is_guest_command_allowed(&snake),
                        _ => false,
                    }
                };

                let eval = policy.evaluate_single(principal, action, &res, &authz_ctx);
                let actual_allow = eval.decision == DecisionKind::Allow;
                assert_eq!(
                    actual_allow,
                    expected_allow,
                    "RBAC mismatch for op `{op_str}` (`{snake}`, class={classification}, side_effect={:?}) x caller `{role_label}`: Cedar={actual_allow}, server.rs_oracle={expected_allow}",
                    op_entry.side_effect
                );
                checked_pairs += 1;
            }
        }
    }

    assert_eq!(checked_pairs, 148 * 6);

    // Runtime execution checks through OmniGapEngine::execute for critical subtle boundaries:
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), false);
    let read_ctx = ctx_for(&engine, &OmniCallerCtx::paired("p-r", "read", ip()), false);
    let play_ctx = ctx_for(&engine, &OmniCallerCtx::paired("p-p", "playback", ip()), false);
    let web_ctx = ctx_for(&engine, &OmniCallerCtx::admin_web(ip()), false);

    // `getPlaybackState` & `audioStop` are playback-tier (denied to paired(read) & guest, allowed to playback)
    let e = gql_err(&engine, &read_ctx, "query { getPlaybackState { device_id is_playing } }", None).await;
    assert!(matches!(
        e[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));
    let e = gql_err(&engine, &guest_ctx, "mutation { audioStop }", None).await;
    assert!(matches!(
        e[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));
    let pb_res = gql(&engine, &play_ctx, "query { getPlaybackState { device_id is_playing } }", None).await;
    assert!(pb_res.get("getPlaybackState").is_some());

    // `roomSaveAsPlaylist` is write-only (denied to paired(playback) & guest)
    let e = gql_err(
        &engine,
        &play_ctx,
        "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Mix\") { ok playlist_id } }",
        None,
    )
    .await;
    assert!(matches!(
        e[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));

    // `revokePairedDeviceCmd` & `setAgentSettings` are HTTP-exposed write (allowed to admin-web, denied to playback)
    let e = gql_err(
        &engine,
        &play_ctx,
        "mutation { revokePairedDeviceCmd(id: \"nonexistent\") { ok id } }",
        None,
    )
    .await;
    assert!(matches!(
        e[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));
    let revoke_ok = gql(
        &engine,
        &web_ctx,
        "mutation { revokePairedDeviceCmd(id: \"nonexistent\") { ok id } }",
        None,
    )
    .await;
    assert_eq!(revoke_ok["revokePairedDeviceCmd"]["ok"], true);

    // `host:desktop` op (`getServerInfo`) blocked to `admin-web`
    let e = gql_err(&engine, &web_ctx, "query { getServerInfo { port url } }", None).await;
    assert!(matches!(
        e[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));

    // Agent ApprovalGate: `agent:desktop` proposing `deleteTrack` pauses for ApprovalRequired; `agent:web` gets Forbidden/UnknownField
    let agent_desktop = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), true);
    let agent_web = ctx_for(&engine, &OmniCallerCtx::admin_web(ip()), true);
    let e = gql_err(
        &engine,
        &agent_desktop,
        "mutation { deleteTrack(id: \"t1\") }",
        None,
    )
    .await;
    assert_eq!(e[0].code(), ErrorCode::ApprovalRequired);
    let e = gql_err(
        &engine,
        &agent_web,
        "mutation { deleteTrack(id: \"t1\") }",
        None,
    )
    .await;
    assert!(matches!(
        e[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));
    // Agent calling T2 `downloadYoutube` also requires approval
    let e = gql_err(
        &engine,
        &agent_desktop,
        "mutation { downloadYoutube(url: \"https://youtube.com/watch?v=abc123def45\") { taskId message } }",
        None,
    )
    .await;
    assert_eq!(e[0].code(), ErrorCode::ApprovalRequired);
}

#[tokio::test]
async fn m3_library_crud_sql_batching_saga_and_lofty_undo() {
    let (dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    // Write a real valid MP3 frame file in TempDir so lofty tag editing & rollback are genuinely tested.
    let mp3_path = dir.path().join("track_lofty_test.mp3");
    std::fs::write(&mp3_path, minimal_mp3_bytes()).expect("write synthetic mp3");
    {
        use lofty::prelude::{Accessor, TagExt, TaggedFileExt};
        let mut tf = lofty::probe::Probe::open(&mp3_path)
            .expect("probe open")
            .read()
            .expect("probe read");
        let tag_type = tf.primary_tag_type();
        tf.insert_tag(lofty::tag::Tag::new(tag_type));
        let tag = tf.primary_tag_mut().unwrap();
        tag.set_title("Orig Title".to_owned());
        tag.set_artist("Orig Artist".to_owned());
        tag.set_album("Orig Album".to_owned());
        tag.set_genre("Ambient".to_owned());
        tag.save_to_path(&mp3_path, lofty::config::WriteOptions::default())
            .expect("save initial ID3");
    }

    let mp3_str = mp3_path.to_string_lossy().to_string();
    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "trk-lofty", "Orig Title", "Orig Artist", "Orig Album", &mp3_str);
            insert_sample_track(conn, "trk-2", "Midnight Jazz", "Orig Artist", "Orig Album", "/nonexistent/2.mp3");
            Ok(())
        })
        .expect("seed tracks");

    // Seed Track.lyrics + Track.cachedEq
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation { saveTrackLyrics(trackId: "trk-lofty", lrcContent: "[00:01.00]Hello", source: "manual") }"#,
        None,
    )
    .await;
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation { cacheTrackEq(trackId: "trk-lofty", presetName: "Warm", gains: [2.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], source: "manual") }"#,
        None,
    )
    .await;

    // Create playlist & add tracks
    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { createPlaylist(name: "Night Mix", description: "chill") { id name } }"#,
        None,
    )
    .await;
    let pl_id = created["createPlaylist"]["id"].as_str().unwrap().to_owned();
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation Add($pl: ID!, $t: ID!) { addTrackToPlaylist(playlistId: $pl, trackId: $t) }"#,
        Some(json!({ "pl": pl_id, "t": "trk-lofty" })),
    )
    .await;

    // Verify intra-branch SQL WHERE IN batching across Albums, Artists, Playlists, Track.lyrics, Track.cachedEq
    let hydrated = gql(
        &engine,
        &desktop_ctx,
        r#"
        query {
            getAlbums { id title tracks { id title } }
            getArtists { id name tracks { id title } }
            getPlaylists { id name tracks { id title } }
            getTracks(id: "trk-lofty") { id title lyrics { lrc_content source } cachedEq }
        }
        "#,
        None,
    )
    .await;
    assert_eq!(hydrated["getAlbums"][0]["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(hydrated["getArtists"][0]["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(hydrated["getPlaylists"][0]["tracks"][0]["id"], "trk-lofty");
    assert_eq!(hydrated["getTracks"][0]["lyrics"]["lrc_content"], "[00:01.00]Hello");
    assert_eq!(hydrated["getTracks"][0]["cachedEq"][0], 2.0);

    // Mutate lofty physical tags + DB metadata via `batchEditMetadata`, verify change, then Undo & assert full restoration!
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation { batchEditMetadata(trackIds: ["trk-lofty"], artist: "Edited Artist", album: "Edited Album", genre: "Techno") }"#,
        None,
    )
    .await;
    {
        use lofty::prelude::{Accessor, TaggedFileExt};
        let tf = lofty::probe::Probe::open(&mp3_path).unwrap().read().unwrap();
        let tag = tf.primary_tag().unwrap();
        assert_eq!(tag.artist().as_deref(), Some("Edited Artist"));
        assert_eq!(tag.album().as_deref(), Some("Edited Album"));
    }

    // Undo via librarian.undoLastAgentAction -> restores BOTH SQLite & physical lofty ID3 tags!
    let undo_res = gql(
        &engine,
        &desktop_ctx,
        "mutation { undoLastAgentAction { message } }",
        None,
    )
    .await;
    assert!(undo_res["undoLastAgentAction"]["message"]
        .as_str()
        .is_some_and(|s| s.contains("Đã hoàn tác")));
    {
        use lofty::prelude::{Accessor, TaggedFileExt};
        let tf = lofty::probe::Probe::open(&mp3_path).unwrap().read().unwrap();
        let tag = tf.primary_tag().unwrap();
        assert_eq!(tag.artist().as_deref(), Some("Orig Artist"));
        assert_eq!(tag.album().as_deref(), Some("Orig Album"));
    }
    let after_undo = gql(
        &engine,
        &desktop_ctx,
        r#"query { getTracks(id: "trk-lofty") { id artist album } }"#,
        None,
    )
    .await;
    assert_eq!(after_undo["getTracks"][0]["artist"], "Orig Artist");

    // Cordis 2-Phase Saga @compensate rollback test:
    // Step 1 creates playlist; Step 2 fails (`updatePlaylist` non-existent? Better: `deletePlaylist` non-existent or invalid arg).
    // Wait: let's fail Step 2 via missing required field in `library.removeTrackFromPlaylist` so Step 1 triggers `@compensate`!
    let saga_steps = vec![
        SagaStep {
            step_id: "create-temp-pl".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.createPlaylist".to_owned(),
            arguments: json!({ "name": "Temp Saga Playlist" }),
            compensate_operation: String::new(), // auto-resolved from compensation_map -> library.deletePlaylist
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("m3-saga-create-1".to_owned()),
        },
        SagaStep {
            step_id: "fail-step".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.updatePlaylist".to_owned(),
            arguments: json!({ "id": "definitely-missing-pl" }), // missing required `name` triggers failure
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("m3-saga-fail-2".to_owned()),
        },
    ];
    let outcome = engine
        .execute_saga(&desktop_ctx, "m3-saga-1", "library", &saga_steps, false)
        .await
        .expect("saga runner executes");
    assert!(
        matches!(outcome, SagaOutcome::Failed { .. }),
        "expected Failed (with reverse rollback) saga outcome, got {outcome:?}"
    );
    let pls = gql(&engine, &desktop_ctx, "query { getPlaylists { id name } }", None).await;
    assert!(
        !pls["getPlaylists"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "Temp Saga Playlist"),
        "Saga @compensate must have deleted Temp Saga Playlist"
    );
}

#[tokio::test]
async fn m3_cross_branch_join_room_track_and_track_memories() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "trk-join-1", "Sunset Boulevard", "Neon Wave", "Synth Nights", "/tmp/join1.mp3");
            Ok(())
        })
        .expect("seed track");

    // 1. Add memory tied to `trk-join-1` for `library_Track.memories` @join
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation { addAgentMemory(memoryType: "note", content: "Best played at night", trackId: "trk-join-1", scope: "global") { ok id contextNodeId } }"#,
        None,
    )
    .await;

    let tracks_with_mem = gql(
        &engine,
        &desktop_ctx,
        r#"query { getTracks(id: "trk-join-1") { id title memories { id type content } } }"#,
        None,
    )
    .await;
    let mems = tracks_with_mem["getTracks"][0]["memories"]
        .as_array()
        .expect("memories array");
    assert_eq!(mems.len(), 1);
    assert_eq!(mems[0]["content"], "Best played at night");

    // 2. Create room: first inspect idle null-key edge case (`playback.track` == Null without calling upstream)
    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { roomCreate(name: "Join Room") { room { meta { id name } } } }"#,
        None,
    )
    .await;
    let room_id = created["roomCreate"]["room"]["meta"]["id"]
        .as_str()
        .expect("room id")
        .to_owned();

    let idle_room = gql(
        &engine,
        &desktop_ctx,
        r#"query R($id: ID!) { roomGet(roomId: $id) { meta { id name } playback { trackId track { id title artist } } } }"#,
        Some(json!({ "id": room_id })),
    )
    .await;
    assert!(idle_room["roomGet"]["playback"]["trackId"].is_null());
    assert!(idle_room["roomGet"]["playback"]["track"].is_null());

    // 3. Queue track + play -> cross-branch @join populates `playback.track`
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation Q($r: ID!, $t: ID!) { roomQueueAdd(roomId: $r, trackId: $t) { ok } }"#,
        Some(json!({ "r": room_id, "t": "trk-join-1" })),
    )
    .await;
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation P($r: ID!) { roomPlay(roomId: $r) { ok } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;

    let playing_room = gql(
        &engine,
        &desktop_ctx,
        r#"query R($id: ID!) { roomGet(roomId: $id) { meta { id } playback { trackId is_playing track { id title artist } } } }"#,
        Some(json!({ "id": room_id })),
    )
    .await;
    assert_eq!(playing_room["roomGet"]["playback"]["trackId"], "trk-join-1");
    assert_eq!(playing_room["roomGet"]["playback"]["track"]["id"], "trk-join-1");
    assert_eq!(
        playing_room["roomGet"]["playback"]["track"]["title"],
        "Sunset Boulevard"
    );
}

#[tokio::test]
async fn m3_rooms_v2_lifecycle_and_anti_spoofing() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), false);

    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "trk-r1", "Cafe Acoustic", "Guitarist", "Morning", "/tmp/r1.mp3");
            Ok(())
        })
        .expect("seed room track");

    // Host creates room
    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { roomCreate(name: "Cafe Room", isPinned: true, requestPolicy: "approval") { room { meta { id } } } }"#,
        None,
    )
    .await;
    let room_id = created["roomCreate"]["room"]["meta"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Guest attempting to set isPinned: true on create MUST fail due to verified _caller_permission != write
    let spoof_err = gql_err(
        &engine,
        &guest_ctx,
        r#"mutation { roomCreate(name: "Spoof Pin", ownerDeviceId: "g1", isPinned: true) { room { meta { id } } } }"#,
        None,
    )
    .await;
    assert!(
        spoof_err[0].code() == ErrorCode::Forbidden || spoof_err[0].message().contains("is_pinned"),
        "expected guest pin failure, got {:?}",
        spoof_err
    );

    // Guest joins room and receives constant-time verified member_token
    let join1 = gql(
        &engine,
        &guest_ctx,
        r#"mutation J($r: ID!) { roomJoin(roomId: $r, deviceId: "guest-phone-1", deviceName: "Phone 1") { role member_token } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    let tok1 = join1["roomJoin"]["member_token"]
        .as_str()
        .expect("member token")
        .to_owned();

    // Wrong member_token MUST fail roomRequestAdd
    let bad_req = gql_err(
        &engine,
        &guest_ctx,
        r#"mutation A($r: ID!) { roomRequestAdd(roomId: $r, trackId: "trk-r1", deviceId: "guest-phone-1", memberToken: "wrong-token") { status request_id } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    assert!(bad_req[0].message().contains("member_token") || bad_req[0].code() == ErrorCode::Forbidden);

    // Valid member_token submits request
    let add_req = gql(
        &engine,
        &guest_ctx,
        r#"mutation A($r: ID!, $tok: String!) { roomRequestAdd(roomId: $r, trackId: "trk-r1", deviceId: "guest-phone-1", memberToken: $tok, note: "please!") { status request_id } }"#,
        Some(json!({ "r": room_id, "tok": tok1 })),
    )
    .await;
    let req_id = add_req["roomRequestAdd"]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Second guest joins & votes
    let join2 = gql(
        &engine,
        &guest_ctx,
        r#"mutation J($r: ID!) { roomJoin(roomId: $r, deviceId: "guest-phone-2", deviceName: "Phone 2") { role member_token } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    let tok2 = join2["roomJoin"]["member_token"].as_str().unwrap().to_owned();
    let vote = gql(
        &engine,
        &guest_ctx,
        r#"mutation V($r: ID!, $req: ID!, $tok: String!) { roomRequestVote(roomId: $r, requestId: $req, deviceId: "guest-phone-2", memberToken: $tok) { ok upvotes } }"#,
        Some(json!({ "r": room_id, "req": req_id, "tok": tok2 })),
    )
    .await;
    assert_eq!(vote["roomRequestVote"]["upvotes"].as_f64(), Some(2.0));

    // Host approves -> plays next / queues, and queries list
    gql(
        &engine,
        &desktop_ctx,
        r#"mutation App($r: ID!, $req: ID!) { roomRequestApprove(roomId: $r, requestId: $req, mode: "append") { ok } }"#,
        Some(json!({ "r": room_id, "req": req_id })),
    )
    .await;
    let reqs = gql(
        &engine,
        &guest_ctx,
        r#"query L($r: ID!) { roomRequestList(roomId: $r) { id } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    assert_eq!(reqs["roomRequestList"].as_array().unwrap().len(), 0);

    // Share info + Café guest-token gating toggle (`setGuestAccess` false/true)
    let share = gql(&engine, &guest_ctx, "query { getRoomShareInfo { guestEnabled guestToken } }", None).await;
    assert_eq!(share["getRoomShareInfo"]["guestEnabled"], true);
    assert_eq!(share["getRoomShareInfo"]["guestToken"], "test-guest-token");
    gql(&engine, &desktop_ctx, "mutation { setGuestAccess(enabled: false) }", None).await;
    let share_off = gql(&engine, &guest_ctx, "query { getRoomShareInfo { guestEnabled guestToken } }", None).await;
    assert_eq!(share_off["getRoomShareInfo"]["guestEnabled"], false);
    assert!(share_off["getRoomShareInfo"]["guestToken"].is_null());
    gql(&engine, &desktop_ctx, "mutation { setGuestAccess(enabled: true) }", None).await;
    let share_on = gql(&engine, &guest_ctx, "query { getRoomShareInfo { guestEnabled guestToken } }", None).await;
    assert_eq!(share_on["getRoomShareInfo"]["guestEnabled"], true);
    assert_eq!(share_on["getRoomShareInfo"]["guestToken"], "test-guest-token");

    gql(
        &engine,
        &guest_ctx,
        r#"mutation Hb($r: ID!, $tok: String!) { roomHeartbeat(roomId: $r, deviceId: "guest-phone-2", memberToken: $tok) { ok } }"#,
        Some(json!({ "r": room_id, "tok": tok2 })),
    )
    .await;
    gql(
        &engine,
        &guest_ctx,
        r#"mutation Lv($r: ID!, $tok: String!) { roomLeave(roomId: $r, deviceId: "guest-phone-2", memberToken: $tok) { ok } }"#,
        Some(json!({ "r": room_id, "tok": tok2 })),
    )
    .await;
}

#[tokio::test]
async fn m3_sync_librarian_system_and_media_runtime_contracts() {
    let (dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), false);
    let paired_a = ctx_for(&engine, &OmniCallerCtx::paired("dev-a", "read", ip()), false);
    let paired_b = ctx_for(&engine, &OmniCallerCtx::paired("dev-b", "read", ip()), false);
    let paired_play = ctx_for(&engine, &OmniCallerCtx::paired("dev-p", "playback", ip()), false);

    // 1. `sync` targeted SSE isolation: guest action MUST carry guest device_id and NEVER target desktop
    let mut rx = handles.subscribe_events();
    let sse_res = gql(
        &engine,
        &guest_ctx,
        r#"mutation { clientNavigateUi(tab: "rooms", targetDeviceId: "guest-browser-1") { ok targetDeviceId tab } }"#,
        None,
    )
    .await;
    assert_eq!(sse_res["clientNavigateUi"]["targetDeviceId"], "guest-browser-1");
    let (ev_name, ev_payload) = rx.try_recv().expect("SSE event emitted");
    assert_eq!(ev_name, "agent-navigate");
    assert_eq!(ev_payload["target_device_id"], "guest-browser-1");

    // Guest trying to target "desktop" host speakers is denied
    let desktop_hijack = gql_err(
        &engine,
        &guest_ctx,
        r#"mutation { clientPlaybackAction(action: "pause", targetDeviceId: "desktop") { ok targetDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(desktop_hijack[0].code(), ErrorCode::Forbidden);

    // Cross-device playback snapshot
    gql(
        &engine,
        &paired_play,
        r#"mutation { publishPlaybackState(deviceId: "dev-p", isPlaying: true, positionSeconds: 12.5, volume: 0.7) { ok } }"#,
        None,
    )
    .await;
    let pb = gql(&engine, &paired_play, "query { getPlaybackState { device_id is_playing } }", None).await;
    assert_eq!(pb["getPlaybackState"]["device_id"], "dev-p");
    assert_eq!(pb["getPlaybackState"]["is_playing"], true);

    // 2. `librarian` owner_device_id session isolation & SqliteContextStore ScopeSpec/SUPERSEDES sync
    let chat_a = gql(
        &engine,
        &paired_a,
        r#"mutation { agentChat(sessionId: "sess-a", prompt: "Hi AI", deviceId: "dev-a") { reply sessionId ownerDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(chat_a["agentChat"]["ownerDeviceId"], "dev-a");

    let e = gql_err(
        &engine,
        &paired_b,
        r#"query { getChatSession(sessionId: "sess-a", deviceId: "dev-b") { id } }"#,
        None,
    )
    .await;
    assert!(e[0].code() == ErrorCode::Forbidden || e[0].message().contains("403"));

    // Add memory synced to SqliteContextStore with ScopeSpec::Private & SUPERSEDES edge
    let m1 = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { addAgentMemory(memoryType: "preference", content: "Old preference", scope: "global") { ok id contextNodeId } }"#,
        None,
    )
    .await;
    let m1_id = m1["addAgentMemory"]["id"].as_str().unwrap().to_owned();
    let m1_node = m1["addAgentMemory"]["contextNodeId"].as_str().unwrap().to_owned();

    let m2 = gql(
        &engine,
        &desktop_ctx,
        r#"mutation Sup($old: ID!) { addAgentMemory(memoryType: "preference", content: "Updated preference", scope: "global", supersedesId: $old) { ok id contextNodeId } }"#,
        Some(json!({ "old": m1_id })),
    )
    .await;
    let m2_node = m2["addAgentMemory"]["contextNodeId"].as_str().unwrap().to_owned();

    let trav = engine
        .stores()
        .context
        .traverse(
            &gap_core::ids::TenantScope::new(omni_tenant_id()),
            &StoreCaller::new("desktop"),
            &TraverseQuery {
                from: gap_store::types::NodeId::new(&m2_node).unwrap(),
                edge_types: Some(vec![gap_store::types::EdgeType::new("SUPERSEDES").unwrap()]),
                direction: Direction::Outbound,
                max_depth: 1,
                strategy: TraverseStrategy::Bfs,
                as_of: None,
                scopes: None,
                first: 10,
                visited_cap: Some(100),
                after: None,
            },
        )
        .expect("context traverse");
    assert!(
        trav.nodes.iter().any(|n| n.id.as_str() == m1_node),
        "SUPERSEDES edge must traverse from m2 -> m1 in SqliteContextStore"
    );

    // 3. `system`: verified getAuthInfo ignores client spoofs; isolated settings + pairing + revoke
    let auth_guest = gql(&engine, &guest_ctx, "query { getAuthInfo { permission is_guest } }", None).await;
    assert_eq!(auth_guest["getAuthInfo"]["permission"], "read");
    assert_eq!(auth_guest["getAuthInfo"]["is_guest"], true);

    gql(
        &engine,
        &desktop_ctx,
        r#"mutation { setAgentSettings(agentModel: "qwen3-coder", apiBaseUrl: "http://127.0.0.1:11434/v1") { agent_model } }"#,
        None,
    )
    .await;
    let cfg = gql(&engine, &desktop_ctx, "query { getAgentSettings { agent_model } }", None).await;
    assert_eq!(cfg["getAgentSettings"]["agent_model"], "qwen3-coder");

    let pair_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { startPairingCmd(permissionLevel: "playback", deviceName: "iPad") { code } }"#,
        None,
    )
    .await;
    assert!(pair_res["startPairingCmd"]["code"].as_str().is_some());

    // 4. `media`: T2 dry-run URL validation + NGC Task lifecycle
    let dry = gql(
        &engine,
        &desktop_ctx,
        r#"mutation @dryRun { downloadYoutube(url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ") { taskId message } }"#,
        None,
    )
    .await;
    assert_eq!(
        dry["downloadYoutube"]["wouldDownload"],
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
    );

    let bad_url = gql_err(
        &engine,
        &desktop_ctx,
        r#"mutation { downloadYoutube(url: "--exec=rm -rf /") { taskId message } }"#,
        None,
    )
    .await;
    assert!(!bad_url.is_empty());

    // Also test MediaConnector direct NGC task RPC cancellation contract
    let media_conn = MediaConnector::new(Arc::clone(&handles));
    let _ = dir.path();
    let scope = || CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(10));
    let err_start = media_conn
        .start_task(
            StartTaskRequest {
                ctx: None,
                operation: "downloadYoutube".to_owned(),
                message: Some(crate::connectors::map_to_prost_struct(
                    json!({ "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ" })
                        .as_object()
                        .unwrap(),
                )),
                context_id: String::new(),
                expect_artifacts: Vec::new(),
            },
            scope(),
        )
        .await;
    // Note: without a watched library folder configured, start_task fails cleanly with domain error
    // "Vui lòng chọn thư mục Library trước khi tải!" (verifying pre-flight validation).
    assert!(err_start.is_err());

    // Verify unknown task returns clean error on get_task & cancel_task
    assert!(
        media_conn
            .get_task(
                GetTaskRequest {
                    ctx: None,
                    task_id: "missing-task".to_owned()
                },
                scope()
            )
            .await
            .is_err()
    );
    assert!(
        media_conn
            .cancel_task(
                CancelTaskRequest {
                    ctx: None,
                    task_id: "missing-task".to_owned(),
                    reason: "test".to_owned()
                },
                scope()
            )
            .await
            .is_err()
    );
    let _ = TaskState::Working;
}

#[tokio::test]
async fn m3_regression_delete_track_confinement_and_agent_approval_roundtrip() {
    let (dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let agent_desktop = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), true);
    let web_ctx = ctx_for(&engine, &OmniCallerCtx::admin_web(ip()), false);

    let lib_dir = dir.path().join("music_lib");
    std::fs::create_dir_all(&lib_dir).unwrap();
    handles
        .with_db_conn(|conn| {
            db::add_library_folder(conn, &lib_dir.to_string_lossy()).map_err(|e| e.to_string())
        })
        .unwrap();
    crate::invalidate_allowed_roots_cache();

    // 1. Untracked file in app_data_dir (e.g. server_token / library.db) MUST NOT be deletable via deleteTrack.
    let secret_file = dir.path().join("server_token");
    std::fs::write(&secret_file, "super-secret-token").unwrap();
    let e_secret = gql_err(
        &engine,
        &desktop_ctx,
        "mutation($fp: String) { deleteTrack(filePath: $fp) }",
        Some(json!({ "fp": secret_file.to_string_lossy() })),
    )
    .await;
    assert_eq!(e_secret[0].code(), ErrorCode::Forbidden);
    assert!(secret_file.exists(), "untracked app_data_dir file must remain untouched");

    // 2. Untracked file inside library folder MUST NOT be deletable via deleteTrack.
    let untracked_in_lib = lib_dir.join("notes.txt");
    std::fs::write(&untracked_in_lib, "keep me").unwrap();
    let e_untracked = gql_err(
        &engine,
        &desktop_ctx,
        "mutation($fp: String) { deleteTrack(filePath: $fp) }",
        Some(json!({ "fp": untracked_in_lib.to_string_lossy() })),
    )
    .await;
    assert_eq!(e_untracked[0].code(), ErrorCode::Forbidden);
    assert!(untracked_in_lib.exists());

    // 3. Registered track: agent:desktop proposes -> ApprovalRequired -> desktop human approves -> re-execute deletes file & row!
    let tracked_mp3 = lib_dir.join("registered.mp3");
    std::fs::write(&tracked_mp3, minimal_mp3_bytes()).unwrap();
    let tracked_str = tracked_mp3.to_string_lossy().to_string();
    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "trk-del-1", "Delete Me", "Artist", "Album", &tracked_str);
            Ok(())
        })
        .unwrap();

    let proposal = engine
        .execute(
            &agent_desktop,
            GraphqlRequest {
                query: Some(r#"mutation { deleteTrack(id: "trk-del-1") }"#.to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(proposal.errors[0].code(), ErrorCode::ApprovalRequired);
    let pending = proposal.extensions["gap"]["pendingApprovals"]
        .as_array()
        .expect("pendingApprovals array");
    let task_id = pending[0]["task_id"].as_str().expect("task_id");
    let approval_id = pending[0]["approval_id"].as_str().expect("approval_id");
    let pending_idem = pending[0]["idempotency_key"].as_str().expect("idempotency_key");

    let decide = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ gap {{ decideApproval(taskId: "{task_id}", approvalId: "{approval_id}", decision: APPROVE, note: "approved") {{ id state }} }} }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert!(decide.errors.is_empty(), "{:?}", decide.errors);
    let proof_json = decide.extensions["gap"]["approvalProof"].clone();

    // Negative test: re-executing with a DIFFERENT idempotencyKey MUST NOT accept the proof
    let mut mismatch_exts = serde_json::Map::new();
    mismatch_exts.insert(
        "gap".to_owned(),
        json!({ "idempotencyKey": "wrong-idem-key", "approvalProof": proof_json.clone() }),
    );
    let mismatch_exec = engine
        .execute(
            &agent_desktop,
            GraphqlRequest {
                query: Some(r#"mutation { deleteTrack(id: "trk-del-1") }"#.to_owned()),
                extensions: mismatch_exts,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(mismatch_exec.errors[0].code(), ErrorCode::Forbidden);

    // Matching idempotencyKey + verified ApprovalProof succeeds and deletes the registered track
    let mut exts = serde_json::Map::new();
    exts.insert(
        "gap".to_owned(),
        json!({ "idempotencyKey": pending_idem, "approvalProof": proof_json }),
    );

    let exec_approved = engine
        .execute(
            &agent_desktop,
            GraphqlRequest {
                query: Some(r#"mutation { deleteTrack(id: "trk-del-1") }"#.to_owned()),
                extensions: exts,
                ..Default::default()
            },
        )
        .await;
    assert!(exec_approved.errors.is_empty(), "{:?}", exec_approved.errors);
    assert_eq!(exec_approved.data.unwrap()["deleteTrack"], json!(true));
    assert!(!tracked_mp3.exists(), "registered track file should be removed");
    let still_exists = handles
        .with_db_reader(|conn| db::get_track_by_id(conn, "trk-del-1").map_err(|e| e.to_string()))
        .unwrap();
    assert!(still_exists.is_none());

    // 4. resolveStreamMatches blocked to non-desktop admin-web
    let e_stream = gql_err(
        &engine,
        &web_ctx,
        r#"query { resolveStreamMatches(videoIds: ["dQw4w9WgXcQ"]) }"#,
        None,
    )
    .await;
    assert!(matches!(
        e_stream[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));

    // 5. Agent destructive boundaries & paired(read) agent scope boundaries
    let e_del_pl = gql_err(
        &engine,
        &agent_desktop,
        r#"mutation { deletePlaylist(playlistId: "pl-x") }"#,
        None,
    )
    .await;
    assert_eq!(e_del_pl[0].code(), ErrorCode::ApprovalRequired);

    let e_clear_mem = gql_err(
        &engine,
        &agent_desktop,
        "mutation { clearAgentMemories { ok } }",
        None,
    )
    .await;
    assert_eq!(e_clear_mem[0].code(), ErrorCode::ApprovalRequired);

    let agent_paired_read = ctx_for(
        &engine,
        &OmniCallerCtx::paired("cli-read", "read", ip()),
        true,
    );
    let e_pr_pl = gql_err(
        &engine,
        &agent_paired_read,
        r#"mutation { createPlaylist(name: "No") { id } }"#,
        None,
    )
    .await;
    assert!(matches!(
        e_pr_pl[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));
    let e_pr_sync = gql_err(
        &engine,
        &agent_paired_read,
        r#"mutation { sendRemoteCommand(command: "pause") { ok } }"#,
        None,
    )
    .await;
    assert!(matches!(
        e_pr_sync[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));
}

#[tokio::test]
async fn m3_regression_memory_guest_isolation_private_scope_and_track_filter() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let paired_a = ctx_for(&engine, &OmniCallerCtx::paired("dev-a", "write", ip()), false);
    let paired_b = ctx_for(&engine, &OmniCallerCtx::paired("dev-b", "write", ip()), false);
    let paired_playback = ctx_for(&engine, &OmniCallerCtx::paired("dev-p", "playback", ip()), false);
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), false);

    // Paired playback cannot call write-tier addAgentMemory (RBAC parity with server.rs)
    let e_pb = gql_err(
        &engine,
        &paired_playback,
        r#"mutation { addAgentMemory(memoryType: "note", content: "nope") { ok id } }"#,
        None,
    )
    .await;
    assert!(matches!(
        e_pb[0].code(),
        ErrorCode::Forbidden | ErrorCode::UnknownField
    ));

    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "trk-bass", "Neon Bass", "Synth", "Night", "/m/bass.mp3");
            Ok(())
        })
        .unwrap();

    // Global track-linked memory whose content intentionally omits "trk-bass"
    let g_add = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { addAgentMemory(memoryType: "note", content: "boost sub bass slightly", scope: "global", trackId: "trk-bass") { ok id contextNodeId } }"#,
        None,
    )
    .await;
    let g_id = g_add["addAgentMemory"]["id"].as_str().unwrap().to_owned();

    // Private memory from paired dev-a
    let a_add = gql(
        &engine,
        &paired_a,
        r#"mutation { addAgentMemory(memoryType: "preference", content: "dev-a confidential preset", scope: "private") { ok id contextNodeId } }"#,
        None,
    )
    .await;
    let a_id = a_add["addAgentMemory"]["id"].as_str().unwrap().to_owned();
    assert!(a_id.starts_with("priv_"));

    // Private memory from paired dev-b
    let _b_add = gql(
        &engine,
        &paired_b,
        r#"mutation { addAgentMemory(memoryType: "preference", content: "dev-b secret mood", scope: "private") { ok id contextNodeId } }"#,
        None,
    )
    .await;

    // 1. Cafe Guest MUST receive [] (never leak host or paired memories)
    let guest_mems = gql(&engine, &guest_ctx, "query { getAgentMemories { id content } }", None).await;
    assert_eq!(guest_mems["getAgentMemories"], json!([]));

    // 2. Direct getAgentMemories(trackId: "trk-bass") finds the global track-linked memory!
    let by_track = gql(
        &engine,
        &desktop_ctx,
        r#"query { getAgentMemories(trackId: "trk-bass") { id content trackId } }"#,
        None,
    )
    .await;
    let by_track_arr = by_track["getAgentMemories"].as_array().unwrap();
    assert!(by_track_arr.iter().any(|m| m["id"] == g_id && m["trackId"] == "trk-bass"));

    // 3. dev-a sees Global + dev-a's Private memory, NEVER dev-b's Private memory!
    let a_mems = gql(&engine, &paired_a, "query { getAgentMemories { id content scope } }", None).await;
    let a_arr = a_mems["getAgentMemories"].as_array().unwrap();
    assert!(a_arr.iter().any(|m| m["content"] == "boost sub bass slightly"));
    assert!(a_arr.iter().any(|m| m["content"] == "dev-a confidential preset"));
    assert!(!a_arr.iter().any(|m| m["content"] == "dev-b secret mood"));

    // 4. dev-b sees Global + dev-b's Private memory, NEVER dev-a's Private memory!
    let b_mems = gql(&engine, &paired_b, "query { getAgentMemories { id content scope } }", None).await;
    let b_arr = b_mems["getAgentMemories"].as_array().unwrap();
    assert!(b_arr.iter().any(|m| m["content"] == "dev-b secret mood"));
    assert!(!b_arr.iter().any(|m| m["content"] == "dev-a confidential preset"));

    // 5. dev-b cannot delete dev-a's Private memory!
    let _ = gql(
        &engine,
        &paired_b,
        "mutation($id: ID!) { deleteAgentMemory(id: $id) { ok id } }",
        Some(json!({ "id": a_id })),
    )
    .await;
    let a_after = gql(&engine, &paired_a, "query { getAgentMemories { id content } }", None).await;
    assert!(a_after["getAgentMemories"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["content"] == "dev-a confidential preset"));
}

#[tokio::test]
async fn m3_regression_sync_host_spoofing_and_cross_device_isolation() {
    let (_dir, _handles, engine) = setup_test_engine().await;
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), false);
    let paired_p1 = ctx_for(&engine, &OmniCallerCtx::paired("tab-1", "playback", ip()), false);

    // Guest targeting "host" or "desktop" is rejected
    let e_guest_host = gql_err(
        &engine,
        &guest_ctx,
        r#"mutation { clientPlaybackAction(action: "pause", targetDeviceId: "host") { ok targetDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(e_guest_host[0].code(), ErrorCode::Forbidden);

    let e_guest_desk = gql_err(
        &engine,
        &guest_ctx,
        r#"mutation { clientNavigateUi(tab: "rooms", targetDeviceId: "desktop") { ok targetDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(e_guest_desk[0].code(), ErrorCode::Forbidden);

    // Paired playback targeting "host" or another paired device is rejected
    let e_p_host = gql_err(
        &engine,
        &paired_p1,
        r#"mutation { clientSleepTimer(minutes: 5, targetDeviceId: "host") { ok targetDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(e_p_host[0].code(), ErrorCode::Forbidden);

    let e_p_other = gql_err(
        &engine,
        &paired_p1,
        r#"mutation { clientSleepTimer(minutes: 5, targetDeviceId: "tab-2") { ok targetDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(e_p_other[0].code(), ErrorCode::Forbidden);

    // Paired playback without explicit target pins strictly to verified paired_device_id
    let ok_self = gql(
        &engine,
        &paired_p1,
        r#"mutation { clientSleepTimer(minutes: 10) { ok targetDeviceId } }"#,
        None,
    )
    .await;
    assert_eq!(ok_self["clientSleepTimer"]["targetDeviceId"], "tab-1");
}

#[tokio::test]
async fn m3_regression_agent_sync_target_device_and_playback_action_parity() {
    let (_dir, handles, engine) = setup_test_engine().await;
    handles
        .with_db_conn(|conn| {
            insert_sample_track(
                conn,
                "trk-bsb-1",
                "I Want It That Way",
                "Backstreet Boys",
                "Millennium",
                "/music/bsb.mp3",
            );
            Ok(())
        })
        .expect("insert sample track");
    let desktop_agent = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), true);
    let admin_agent = ctx_for(&engine, &OmniCallerCtx::admin_web(ip()), true);
    let guest_agent = ctx_for(&engine, &OmniCallerCtx::guest(ip()), true);
    let paired_read_agent = ctx_for(&engine, &OmniCallerCtx::paired("tab-r", "read", ip()), true);
    let paired_play_agent =
        ctx_for(&engine, &OmniCallerCtx::paired("tab-p", "playback", ip()), true);

    // `clientPlaybackAction(action: "PLAY", target: "<track_id>")` resolves track ID -> `play_track`
    let by_target = gql(
        &engine,
        &admin_agent,
        r#"mutation { clientPlaybackAction(action: "PLAY", target: "trk-bsb-1", targetDeviceId: "desktop") { ok targetDeviceId payload { action track { id } } } }"#,
        None,
    )
    .await;
    assert_eq!(by_target["clientPlaybackAction"]["ok"], true);
    assert_eq!(by_target["clientPlaybackAction"]["payload"]["action"], "play_track");
    assert_eq!(by_target["clientPlaybackAction"]["payload"]["track"]["id"], "trk-bsb-1");

    // Desktop IPC & write-tier admin_web agents targeting "desktop" via targetDeviceId must pass
    for (label, ctx) in [("desktop_ipc", &desktop_agent), ("admin_web", &admin_agent)] {
        let res = gql(
            &engine,
            ctx,
            r#"mutation($q: String) { clientPlaybackAction(action: "play", query: $q, targetDeviceId: "desktop") { ok targetDeviceId } }"#,
            Some(json!({ "q": "I want it that ways" })),
        )
        .await;
        assert_eq!(res["clientPlaybackAction"]["ok"], true, "{label} failed");
        assert_eq!(res["clientPlaybackAction"]["targetDeviceId"], "desktop");
    }

    // Lower-privilege agents (guest, paired read, paired playback) MUST remain blocked from "desktop"
    for (label, ctx) in [
        ("guest", &guest_agent),
        ("paired_read", &paired_read_agent),
        ("paired_playback", &paired_play_agent),
    ] {
        let errs = gql_err(
            &engine,
            ctx,
            r#"mutation { clientPlaybackAction(action: "pause", targetDeviceId: "desktop") { ok targetDeviceId } }"#,
            None,
        )
        .await;
        assert_eq!(errs[0].code(), ErrorCode::Forbidden, "{label} should be forbidden");
    }

    // Action parity: System-1 emitted actions succeed and `volume` normalizes to `set_volume`
    for action in ["set_volume", "stop", "shuffle_on", "repeat_one"] {
        let res = gql(
            &engine,
            &desktop_agent,
            r#"mutation($a: String!) { clientPlaybackAction(action: $a, value: 40, targetDeviceId: "desktop") { ok payload { action } } }"#,
            Some(json!({ "a": action })),
        )
        .await;
        assert_eq!(res["clientPlaybackAction"]["ok"], true, "action={action}");
        assert_eq!(res["clientPlaybackAction"]["payload"]["action"], action);
    }

    let vol_alias = gql(
        &engine,
        &desktop_agent,
        r#"mutation { clientPlaybackAction(action: "volume", value: 65, targetDeviceId: "desktop") { ok payload { action } } }"#,
        None,
    )
    .await;
    assert_eq!(vol_alias["clientPlaybackAction"]["payload"]["action"], "set_volume");
}

#[tokio::test]
async fn m3_regression_audio_dry_run_and_audio_rooms_saga_compensation() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    // 1. Audio @dryRun does NOT mutate eq_presets!
    let dry_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation @dryRun { saveEqPreset(name: "DryPreset", gains: [1,2,3,4,5,5,4,3,2,1]) }"#,
        None,
    )
    .await;
    assert_eq!(dry_res["saveEqPreset"]["wouldSaveEqPreset"], "DryPreset");
    let presets_after_dry = gql(&engine, &desktop_ctx, "query { getEqPresets { name } }", None).await;
    assert!(presets_after_dry["getEqPresets"].as_array().unwrap().is_empty());

    // 2. Audio Saga: saveEqPreset -> failing step triggers @compensate audio.deleteEqPreset
    let audio_steps = vec![
        SagaStep {
            step_id: "save-eq".to_owned(),
            target_branch: "audio".to_owned(),
            operation: "audio.saveEqPreset".to_owned(),
            arguments: json!({
                "name": "SagaEQ",
                "gains": [2.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0]
            }),
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("m3-audio-saga-save-1".to_owned()),
        },
        SagaStep {
            step_id: "fail-save-eq".to_owned(),
            target_branch: "audio".to_owned(),
            operation: "audio.saveEqPreset".to_owned(),
            arguments: json!({ "name": "BadEQ", "gains": [1.0] }), // fails validation -> rolls back SagaEQ
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("m3-audio-saga-fail-2".to_owned()),
        },
    ];
    let audio_saga = engine
        .execute_saga(&desktop_ctx, "m3-audio-saga", "audio", &audio_steps, false)
        .await
        .expect("audio saga executes");
    match audio_saga {
        SagaOutcome::Failed {
            needs_manual_intervention,
            ..
        } => assert!(!needs_manual_intervention),
        other => panic!("expected Failed with clean rollback, got {other:?}"),
    }
    let presets_after_saga = gql(&engine, &desktop_ctx, "query { getEqPresets { name } }", None).await;
    assert!(
        !presets_after_saga["getEqPresets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "SagaEQ"),
        "Saga @compensate must have deleted SagaEQ"
    );

    // 3. Rooms Saga: roomCreate -> failing roomJoin rolls back roomCreate via rooms.roomDelete
    let room_steps = vec![
        SagaStep {
            step_id: "create-room".to_owned(),
            target_branch: "rooms".to_owned(),
            operation: "rooms.roomCreate".to_owned(),
            arguments: json!({ "name": "Temp Saga Room", "ownerDeviceId": "desktop" }),
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("m3-rooms-saga-create-1".to_owned()),
        },
        SagaStep {
            step_id: "fail-join".to_owned(),
            target_branch: "rooms".to_owned(),
            operation: "rooms.roomJoin".to_owned(),
            arguments: json!({ "roomId": "nonexistent-room-id", "deviceId": "web-2" }),
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("m3-rooms-saga-fail-2".to_owned()),
        },
    ];
    let room_saga = engine
        .execute_saga(&desktop_ctx, "m3-rooms-saga", "rooms", &room_steps, false)
        .await
        .expect("rooms saga executes");
    match room_saga {
        SagaOutcome::Failed {
            needs_manual_intervention,
            ..
        } => assert!(!needs_manual_intervention),
        other => panic!("expected Failed with clean roomDelete rollback, got {other:?}"),
    }
    let rooms_left = gql(&engine, &desktop_ctx, "query { roomList { id name } }", None).await;
    assert!(
        !rooms_left["roomList"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "Temp Saga Room"),
        "Saga @compensate must have deleted Temp Saga Room"
    );
    let _ = &handles;
}

#[tokio::test]
async fn m3_regression_media_live_watch_task_and_persistent_cancel_task() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let media_conn = MediaConnector::new(Arc::clone(&handles));
    let scope = || CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(10));

    let tid = media_conn.insert_test_task("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    let tid_str = tid.to_string();

    let mut stream = media_conn
        .watch_task(
            WatchTaskRequest {
                ctx: None,
                task_id: tid_str.clone(),
                from_seq: 1,
            },
            scope(),
        )
        .await
        .expect("watch_task succeeds");

    // 1. Initial Working snapshot arrives
    let ev1 = stream.next().await.expect("initial event").expect("ok");
    assert_eq!(ev1.state, TaskState::Working as i32);
    assert_eq!(ev1.seq, 1);

    // 2. Live progress update streams through broadcast receiver
    media_conn.push_test_progress(&tid_str, "downloading 50%");
    let ev2 = stream.next().await.expect("progress event").expect("ok");
    assert_eq!(ev2.seq, 2);
    assert_eq!(ev2.message, "downloading 50%");

    // 3. cancel_task streams terminal Canceled event AND updates tasks.db
    let canceled = media_conn
        .cancel_task(
            CancelTaskRequest {
                ctx: None,
                task_id: tid_str.clone(),
                reason: "user canceled".to_owned(),
            },
            scope(),
        )
        .await
        .expect("cancel_task succeeds");
    assert_eq!(canceled.state, TaskState::Canceled as i32);

    let ev3 = stream.next().await.expect("canceled event").expect("ok");
    assert_eq!(ev3.state, TaskState::Canceled as i32);
    assert_eq!(ev3.message, "user canceled");
    assert!(stream.next().await.is_none(), "stream must close after terminal state");

    // Verify durable tasks.db persisted Canceled state
    let te = handles.task_engine().expect("TaskEngine present");
    let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
    let rec = te
        .store()
        .get_task(&tenant, tid)
        .expect("get_task")
        .expect("task row");
    assert_eq!(rec.status, StoreTaskStatus::Canceled);
    let _ = &engine;
}

#[tokio::test]
async fn m6_regression_insert_stream_track_preserves_integer_duration_across_prost_struct() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let admin_ctx = ctx_for(&engine, &OmniCallerCtx::admin_web(ip()), false);

    let res = gql(
        &engine,
        &admin_ctx,
        r#"mutation InsertStream($track: media_StreamTrackInput) {
            insertStreamTrack(track: $track) {
                id
                video_id
            }
        }"#,
        Some(json!({
            "track": {
                "video_id": "dQw4w9WgXcQ",
                "title": "Demo",
                "artist": "Artist",
                "duration": 195,
                "thumbnail_url": ""
            }
        })),
    )
    .await;

    let inserted = &res["insertStreamTrack"];
    let inserted_id = inserted["id"].as_str().expect("inserted track ID string");
    assert!(!inserted_id.trim().is_empty(), "expected non-empty track ID");
    assert_eq!(inserted["video_id"], "dQw4w9WgXcQ");

    let stored_duration: i64 = handles
        .with_db_conn(|conn| {
            conn.query_row(
                "SELECT duration FROM tracks WHERE id = ?1",
                [inserted_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
        })
        .expect("query inserted stream track duration from tracks table");
    assert_eq!(
        stored_duration, 195,
        "integer duration must be preserved verbatim across prost::Struct and StreamTrackInput"
    );
}

#[tokio::test]
async fn a2a_task_aborted_at_max_hop() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gap_a2a::{
        A2A_PROTOCOL_VERSION, A2A_VERSION_HEADER, A2aOutboundEnvelope, A2aPeerConfig,
        A2aPeerConnector, A2aPeerTransport, A2aTask, AgentCard, AgentCardConfig, AgentInterface,
        AgentProtocolBinding, GAP_TRACE_EXT_URI, build_agent_card,
    };
    use gap_core::error::{GapResult, NgcErrorCode, NgcErrorInfo};
    use gap_core::traits::{BoxFuture, HttpExchangeRequest, HttpModule};
    use gap_proto::ngc::v1::CallContext;

    use crate::gap_gateway::OMNI_NODE_ID;
    use crate::gap_gateway::http::GapHttpGateway;

    #[derive(Debug)]
    struct SpyPeerTransport {
        peer_card: AgentCard,
        send_calls: Arc<AtomicUsize>,
    }

    impl A2aPeerTransport for SpyPeerTransport {
        fn fetch_agent_card<'a>(
            &'a self,
            _url: &'a str,
        ) -> BoxFuture<'a, gap_ngc_sdk::connector::NgcResult<AgentCard>> {
            Box::pin(std::future::ready(Ok(self.peer_card.clone())))
        }

        fn send_message<'a>(
            &'a self,
            _envelope: &'a A2aOutboundEnvelope,
        ) -> BoxFuture<'a, gap_ngc_sdk::connector::NgcResult<A2aTask>> {
            self.send_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(Err(NgcErrorInfo::new(
                NgcErrorCode::Internal,
                "SpyPeerTransport should never be called when hop limit is exceeded",
            ))))
        }

        fn get_task<'a>(
            &'a self,
            _target_url: &'a str,
            _interface_tenant: Option<&'a str>,
            _headers: &'a BTreeMap<String, String>,
            _task_id: &'a str,
        ) -> BoxFuture<'a, gap_ngc_sdk::connector::NgcResult<A2aTask>> {
            Box::pin(std::future::ready(Err(NgcErrorInfo::new(
                NgcErrorCode::Internal,
                "unused",
            ))))
        }

        fn cancel_task<'a>(
            &'a self,
            _target_url: &'a str,
            _interface_tenant: Option<&'a str>,
            _headers: &'a BTreeMap<String, String>,
            _task_id: &'a str,
        ) -> BoxFuture<'a, gap_ngc_sdk::connector::NgcResult<A2aTask>> {
            Box::pin(std::future::ready(Err(NgcErrorInfo::new(
                NgcErrorCode::Internal,
                "unused",
            ))))
        }
    }

    let (_dir, handles, engine) = setup_test_engine().await;
    let engine = Arc::new(engine);
    let gw = GapHttpGateway::new(
        Arc::clone(&engine),
        Arc::clone(&handles),
        37711,
        false,
        None,
        &[],
    )
    .expect("construct GapHttpGateway");

    let admin = OmniCallerCtx::admin_web(ip());
    let base_ctx = engine.build_request_context(&admin, true);

    // Sanity check: hop = 3 advances to hop = 4 (== OMNI_MAX_HOPS) and succeeds cleanly.
    let hop3_body = serde_json::to_vec(&json!({
        "message": {
            "messageId": "m-hop-3-ok",
            "role": "ROLE_USER",
            "parts": [{
                "data": { "gapql": "{ getAuthInfo { permission is_guest } }" },
                "mediaType": "application/json"
            }],
            "metadata": {
                GAP_TRACE_EXT_URI: { "hop": 3, "path": ["p1", "p2", "p3"] }
            }
        }
    }))
    .unwrap();
    let hop3_resp = gw
        .a2a
        .handle(
            &base_ctx,
            HttpExchangeRequest {
                method: "POST".to_owned(),
                path: "/message:send".to_owned(),
                query: None,
                headers: vec![(A2A_VERSION_HEADER.to_owned(), "1.0".to_owned())],
                body: hop3_body,
            },
        )
        .await
        .expect("hop=3 within ceiling should succeed");
    assert_eq!(hop3_resp.status, 200);

    // Boundary A (Inbound A2A /message:send at hop = 9): aborts with 508 GAP_HOP_LIMIT, never executes mutation.
    let hop9_body = serde_json::to_vec(&json!({
        "message": {
            "messageId": "m-hop-9-abort",
            "role": "ROLE_USER",
            "parts": [{
                "data": { "gapql": "mutation { createPlaylist(name: \"Hop9MustAbort\") { id } }" },
                "mediaType": "application/json"
            }],
            "metadata": {
                GAP_TRACE_EXT_URI: {
                    "hop": 9,
                    "path": ["p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9"]
                }
            }
        }
    }))
    .unwrap();
    let hop9_resp = gw
        .a2a
        .handle(
            &base_ctx,
            HttpExchangeRequest {
                method: "POST".to_owned(),
                path: "/message:send".to_owned(),
                query: None,
                headers: vec![(A2A_VERSION_HEADER.to_owned(), "1.0".to_owned())],
                body: hop9_body,
            },
        )
        .await
        .expect("A2A facade returns HTTP 508 error envelope");
    assert_eq!(hop9_resp.status, 508);
    let hop9_text = String::from_utf8_lossy(&hop9_resp.body);
    assert!(
        hop9_text.contains("GAP_HOP_LIMIT"),
        "expected GAP_HOP_LIMIT in A2A response: {hop9_text}"
    );

    // Boundary B (App-layer OmniGapEngine::execute & DiscoveryService::resolve at hop = 9):
    // aborts before planning/connector execution with ErrorCode::HopLimit.
    let mut hop9_ctx = engine.build_request_context(&OmniCallerCtx::desktop(ip()), true);
    hop9_ctx.hop = 9;
    hop9_ctx.trace.path = vec!["p1".into(), "p2".into(), "p9".into()];

    let eng_resp = engine
        .execute(
            &hop9_ctx,
            GraphqlRequest {
                query: Some("mutation { createPlaylist(name: \"Hop9EngineAbort\") { id } }".to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert!(eng_resp.data.is_none(), "aborted hop=9 response must have data=None");
    assert_eq!(
        eng_resp.errors.first().map(|e| e.code()),
        Some(ErrorCode::HopLimit)
    );

    let resolve_err: GapResult<_> = engine
        .resolve(
            &hop9_ctx,
            DiscoveryRequest {
                intent: "create playlist".to_owned(),
                top_k: 3,
                scopes: Vec::new(),
            },
        )
        .await;
    assert_eq!(
        resolve_err.expect_err("resolve at hop=9 must fail").code(),
        ErrorCode::HopLimit
    );

    let playlists = handles
        .with_db_conn(|conn| db::get_playlists(conn).map_err(|e| e.to_string()))
        .expect("query playlists");
    assert!(
        playlists.is_empty(),
        "hop=9 mutations must never execute against library DB"
    );

    // Boundary C (Outbound A2aPeerConnector at hop_count = 9):
    // fails with FailedPrecondition (GAP_HOP_LIMIT) and sends 0 outbound calls.
    let card_cfg = AgentCardConfig {
        name: "peer-b".to_owned(),
        supported_interfaces: vec![AgentInterface {
            url: "https://peer-b.example.com/a2a".to_owned(),
            protocol_binding: AgentProtocolBinding::HttpJson,
            protocol_version: A2A_PROTOCOL_VERSION.to_owned(),
            tenant: None,
        }],
        ..AgentCardConfig::default()
    };
    let peer_card = build_agent_card(&engine.pin_snapshot(), &card_cfg, None).expect("peer card");
    let send_calls = Arc::new(AtomicUsize::new(0));
    let spy = Arc::new(SpyPeerTransport {
        peer_card: peer_card.clone(),
        send_calls: Arc::clone(&send_calls),
    });
    let connector = A2aPeerConnector::new(A2aPeerConfig::new("peer-b", OMNI_NODE_ID, peer_card), spy);

    let mut req: StartTaskRequest = gap_ngc_sdk::json::from_json_slice(
        br#"{"operation":"gap_gapql","contextId":"ctx-hop-9","message":{"gapql":"{ getAuthInfo { permission is_guest } }"}}"#,
    )
    .expect("start req");
    req.ctx = Some(CallContext {
        tenant_id: omni_tenant_id().as_str().to_owned(),
        request_id: "req-hop-9".to_owned(),
        hop_count: 9,
        trace_path: vec!["p1".into(), "p2".into()],
        ..CallContext::default()
    });
    let peer_err = connector
        .start_task(
            req,
            CallScope::for_test((std::time::Instant::now() + Duration::from_secs(10)).into()),
        )
        .await
        .expect_err("outbound hop_count=9 must abort before forwarding");
    assert_eq!(peer_err.code, NgcErrorCode::FailedPrecondition);
    assert!(
        peer_err.message().contains("GAP_HOP_LIMIT"),
        "expected GAP_HOP_LIMIT, got: {}",
        peer_err.message()
    );
    assert_eq!(
        send_calls.load(Ordering::SeqCst),
        0,
        "outbound peer transport must NOT be invoked when hop_count=9"
    );
}

fn extract_graphql_return_type(sdl: &str) -> Option<String> {
    let bytes = sdl.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut colon_idx = None;
    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b':' if depth == 0 => {
                colon_idx = Some(i);
                break;
            }
            _ => {}
        }
    }
    let after = sdl[colon_idx? + 1..].trim_start();
    let mut ret_depth = 0i32;
    let mut end = after.len();
    for (j, ch) in after.char_indices() {
        match ch {
            '[' => ret_depth += 1,
            ']' => ret_depth -= 1,
            '@' if ret_depth == 0 => {
                end = j;
                break;
            }
            _ => {}
        }
    }
    let compact: String = after[..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Some(compact)
}

fn sdl_contains_json_scalar(sdl: &str) -> bool {
    let bytes = sdl.as_bytes();
    let mut i = 0usize;
    let mut in_comment = false;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_comment {
            if b == b'\n' {
                in_comment = false;
            }
            i += 1;
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'#' {
            in_comment = true;
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if &sdl[start..i] == "JSON" {
                return true;
            }
            continue;
        }
        i += 1;
    }
    false
}

#[tokio::test]
async fn m3_schema_zero_opaque_json_and_field_projection() {
    let (_dir, _handles, engine) = setup_test_engine().await;
    let snap = engine.pin_snapshot();

    // 1. Assert 0 JSON scalars ANYWHERE (top-level returns, nested object fields, input types,
    //    and `scalar JSON` declarations) across all 7 domain branches (148 ops).
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut sdl_json_branches = Vec::new();
    for branch_name in [
        "library",
        "audio",
        "sync",
        "rooms",
        "media",
        "librarian",
        "system",
    ] {
        let src_text = std::fs::read_to_string(
            manifest_dir.join(format!("src/connectors/{branch_name}.rs")),
        )
        .unwrap_or_else(|e| panic!("read connector `{branch_name}.rs`: {e}"));
        let start = src_text
            .find("const SDL: &str = r#\"")
            .unwrap_or_else(|| panic!("missing `const SDL` in `{branch_name}.rs`"))
            + "const SDL: &str = r#\"".len();
        let rest = &src_text[start..];
        let end = rest
            .find("\"#;")
            .unwrap_or_else(|| panic!("unterminated `const SDL` in `{branch_name}.rs`"));
        if sdl_contains_json_scalar(&rest[..end]) {
            sdl_json_branches.push(branch_name.to_owned());
        }
    }

    assert_eq!(snap.branches.len(), 7, "expected all 7 domain branches");
    let mut total_ops = 0usize;
    let mut checked_qm = 0usize;
    let mut opaque_hits = Vec::new();
    for branch in snap.branches.values() {
        for op in &branch.operations {
            total_ops += 1;
            if matches!(op.kind, OpKind::Query | OpKind::Mutation) {
                checked_qm += 1;
                let ret = extract_graphql_return_type(&op.sdl)
                    .unwrap_or_else(|| panic!("missing return type in SDL `{}`", op.sdl));
                let base_ty = ret.trim_matches(|c| c == '[' || c == ']' || c == '!');
                if base_ty == "JSON" {
                    opaque_hits.push(format!("{} -> {} ({})", op.id, ret, op.sdl));
                }
            }
        }
    }
    assert_eq!(total_ops, 148, "expected 148 operations across 7 branches");
    assert_eq!(checked_qm, 144, "expected 144 Query/Mutation ops (148 - 4 subscriptions)");
    assert!(
        opaque_hits.is_empty(),
        "found forbidden opaque top-level JSON Query/Mutation returns: {opaque_hits:#?}"
    );
    assert!(
        sdl_json_branches.is_empty(),
        "found forbidden `JSON` scalar (nested/input/declaration) in connector SDL schemas: {sdl_json_branches:?}"
    );

    // 2. Assert GraphQL field projection strips omitted fields at the Rust layer
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let auth_proj = gql(
        &engine,
        &desktop_ctx,
        "query { getAuthInfo { permission } }",
        None,
    )
    .await;
    let auth_obj = auth_proj["getAuthInfo"].as_object().expect("AuthInfo obj");
    assert_eq!(auth_obj.get("permission").and_then(Value::as_str), Some("write"));
    assert!(
        !auth_obj.contains_key("is_guest"),
        "omitted field `is_guest` must be stripped by projection: {auth_obj:?}"
    );

    gql(
        &engine,
        &desktop_ctx,
        r#"mutation { publishPlaybackState(deviceId: "desktop", isPlaying: true, positionSeconds: 5.0, volume: 0.8) { ok } }"#,
        None,
    )
    .await;
    let pb_proj = gql(
        &engine,
        &desktop_ctx,
        "query { getPlaybackState { device_id } }",
        None,
    )
    .await;
    let pb_obj = pb_proj["getPlaybackState"]
        .as_object()
        .expect("PlaybackState obj");
    assert!(pb_obj.contains_key("device_id"));
    for omitted in ["device_name", "is_playing", "volume", "shuffle", "repeat_mode"] {
        assert!(
            !pb_obj.contains_key(omitted),
            "omitted PlaybackState field `{omitted}` must be stripped: {pb_obj:?}"
        );
    }

    let share_proj = gql(
        &engine,
        &desktop_ctx,
        "query { getRoomShareInfo { guestEnabled } }",
        None,
    )
    .await;
    let share_obj = share_proj["getRoomShareInfo"]
        .as_object()
        .expect("RoomShareInfo obj");
    assert!(share_obj.contains_key("guestEnabled"));
    for omitted in ["baseUrl", "port", "lan", "lanIp", "guestToken"] {
        assert!(
            !share_obj.contains_key(omitted),
            "omitted RoomShareInfo field `{omitted}` must be stripped: {share_obj:?}"
        );
    }
}

fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

#[test]
fn m3_static_legacy_purge_and_single_tauri_command() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let lib_rs = std::fs::read_to_string(manifest_dir.join("src/lib.rs")).expect("read src/lib.rs");

    let start = lib_rs
        .find("tauri::generate_handler![")
        .expect("lib.rs must invoke tauri::generate_handler!");
    let rest = &lib_rs[start..];
    let end = rest.find(']').expect("closing bracket for generate_handler!");
    let handler_block = &rest[..=end];
    let inner = &handler_block[handler_block.find('[').unwrap() + 1..handler_block.len() - 1];
    let registered: Vec<String> = inner
        .lines()
        .map(|l| {
            l.split("//")
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches(',')
                .to_owned()
        })
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(
        registered.len(),
        1,
        "Tauri generate_handler! must register ONLY gap_execute, found: {registered:?}"
    );
    assert!(
        registered[0].ends_with("gap_execute"),
        "single registered Tauri command must be gap_execute, found: {:?}",
        registered[0]
    );

    let legacy_call = concat!("agent::", "run_agent_loop");
    let mut rs_files = Vec::new();
    collect_rs_files(&manifest_dir.join("src"), &mut rs_files);
    let mut legacy_hits = Vec::new();
    for path in rs_files {
        let text = std::fs::read_to_string(&path).expect("read src rs file");
        if text.contains(legacy_call) {
            legacy_hits.push(path.display().to_string());
        }
    }
    assert!(
        legacy_hits.is_empty(),
        "found banned legacy `{legacy_call}` references in: {legacy_hits:?}"
    );
}

#[tokio::test]
async fn m4_typed_nested_sdl_rooms_sync_media_parity() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), false);

    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "trk-nested-1", "Maiden Voyage", "Herbie Hancock", "Jazz", "/tmp/mv.mp3");
            Ok(())
        })
        .expect("seed nested test track");

    // 1. `rooms`: RoomData.members is [RoomMember!]! array; RoomListEntry.reports & RoomPlayback.{queue,history} typed
    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation {
            roomCreate(name: "Typed Nested Room", ownerName: "Host Mac") {
                room {
                    meta { id name }
                    members { device_id device_name role joined_at last_seen_at }
                    playback { trackId queue { id track_id title } history { id track_id title } }
                    reports { id reason }
                }
            }
        }"#,
        None,
    )
    .await;
    let room = &created["roomCreate"]["room"];
    let room_id = room["meta"]["id"].as_str().expect("room id").to_owned();
    let members = room["members"].as_array().expect("RoomData.members must be array");
    assert!(!members.is_empty());
    assert!(members.iter().any(|m| m["device_id"] == "desktop" && m["role"] == "owner"));

    gql(
        &engine,
        &desktop_ctx,
        r#"mutation Q($r: ID!, $t: ID!) { roomQueueAdd(roomId: $r, trackId: $t) { ok } }"#,
        Some(json!({ "r": room_id, "t": "trk-nested-1" })),
    )
    .await;
    let g_join = gql(
        &engine,
        &guest_ctx,
        r#"mutation J($r: ID!) { roomJoin(roomId: $r, deviceId: "g-nested", deviceName: "G Nested") { member_token } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    let g_tok = g_join["roomJoin"]["member_token"]
        .as_str()
        .expect("guest member_token")
        .to_owned();
    gql(
        &engine,
        &guest_ctx,
        r#"mutation Rep($r: ID!, $tok: String!) { roomReport(roomId: $r, deviceId: "g-nested", memberToken: $tok, reason: "loud") { ok } }"#,
        Some(json!({ "r": room_id, "tok": g_tok })),
    )
    .await;

    let fetched = gql(
        &engine,
        &desktop_ctx,
        r#"query Get($r: ID!) {
            roomGet(roomId: $r) {
                members { device_id role }
                playback { queue { track_id title } history { track_id } }
                reports { id reason }
            }
        }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    assert_eq!(fetched["roomGet"]["playback"]["queue"][0]["track_id"], "trk-nested-1");
    assert_eq!(fetched["roomGet"]["reports"][0]["reason"], "loud");

    let listed = gql(
        &engine,
        &desktop_ctx,
        "query { roomList { id name reports { id reason } } }",
        None,
    )
    .await;
    let list_entry = listed["roomList"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == room_id)
        .expect("room in roomList");
    assert_eq!(list_entry["reports"][0]["reason"], "loud");

    // 2. `sync`: typed PlaybackSnapshotInput, PlaybackTrackInput, RemoteCommandPayloadInput
    let pb_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation Pub($snap: sync_PlaybackSnapshotInput!) { publishPlaybackState(snapshot: $snap) { ok } }"#,
        Some(json!({
            "snap": {
                "device_id": "desktop",
                "device_name": "Host Mac",
                "is_playing": true,
                "position_seconds": 14.2,
                "volume": 0.85,
                "track": { "id": "trk-nested-1", "title": "Maiden Voyage", "artist": "Herbie Hancock", "duration": "320" },
                "queue": [{ "id": "trk-nested-1", "title": "Maiden Voyage", "duration": "320" }]
            }
        })),
    )
    .await;
    assert_eq!(pb_res["publishPlaybackState"]["ok"], true);

    let pb_state = gql(
        &engine,
        &desktop_ctx,
        "query { getPlaybackState { device_id is_playing track { id title duration } queue { id title } } }",
        None,
    )
    .await;
    assert_eq!(pb_state["getPlaybackState"]["track"]["title"], "Maiden Voyage");
    assert_eq!(pb_state["getPlaybackState"]["queue"][0]["id"], "trk-nested-1");

    let rem_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation Cmd($p: sync_RemoteCommandPayloadInput!) { sendRemoteCommand(command: "seek", payload: $p) { ok } }"#,
        Some(json!({ "p": { "seconds": 42.0 } })),
    )
    .await;
    assert_eq!(rem_res["sendRemoteCommand"]["ok"], true);
}

#[tokio::test]
async fn m4_subscription_forwarding_parity_across_all_4_branches() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    // 1. rooms.roomEvents: forwards `agent-room-action` with typed `payload`, drops host-local events
    let mut rooms_sub = engine.execute_stream(
        &desktop_ctx,
        GraphqlRequest {
            query: Some(
                r#"subscription {
                    roomEvents(roomId: "room-sub-1") {
                        event
                        roomId
                        payload { action device_id }
                        timestamp_ms
                    }
                }"#
                .to_owned(),
            ),
            ..Default::default()
        },
    );
    let h1 = Arc::clone(&handles);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        h1.emit_event("window-focus", json!({ "room_id": "room-sub-1" }));
        h1.emit_event(
            "agent-room-action",
            json!({ "room_id": "room-sub-1", "action": "skip", "device_id": "dev-host" }),
        );
    });
    let room_ev = tokio::time::timeout(Duration::from_secs(3), rooms_sub.next())
        .await
        .expect("roomEvents timeout")
        .expect("roomEvents ended");
    assert!(room_ev.errors.is_empty(), "{:?}", room_ev.errors);
    let r_data = &room_ev.data.unwrap()["roomEvents"];
    assert_eq!(r_data["event"], "agent-room-action");
    assert_eq!(r_data["roomId"], "room-sub-1");
    assert_eq!(r_data["payload"]["action"], "skip");
    assert_eq!(r_data["payload"]["device_id"], "dev-host");

    // 2. library.libraryUpdated: forwards `audio-library-updated`
    let mut lib_sub = engine.execute_stream(
        &desktop_ctx,
        GraphqlRequest {
            query: Some(
                r#"subscription {
                    libraryUpdated {
                        event
                        detail
                        timestamp_ms
                    }
                }"#
                .to_owned(),
            ),
            ..Default::default()
        },
    );
    let h2 = Arc::clone(&handles);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        h2.emit_event("audio-library-updated", json!({ "added": 2 }));
    });
    let lib_ev = tokio::time::timeout(Duration::from_secs(3), lib_sub.next())
        .await
        .expect("libraryUpdated timeout")
        .expect("libraryUpdated ended");
    assert!(lib_ev.errors.is_empty(), "{:?}", lib_ev.errors);
    assert_eq!(lib_ev.data.unwrap()["libraryUpdated"]["event"], "audio-library-updated");

    // 3. media.downloadProgress: forwards `stream-progress`, `stream-buffered`, `stream-upgrade-available`
    let mut media_sub = engine.execute_stream(
        &desktop_ctx,
        GraphqlRequest {
            query: Some(
                r#"subscription {
                    downloadProgress {
                        event
                        phase
                        payload { video_id stream_video_id }
                        timestamp_ms
                    }
                }"#
                .to_owned(),
            ),
            ..Default::default()
        },
    );
    let h3 = Arc::clone(&handles);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        h3.emit_event("stream-progress", json!({ "phase": "fetching", "video_id": "yt1" }));
        h3.emit_event("stream-buffered", json!({ "video_id": "yt1" }));
        h3.emit_event("stream-upgrade-available", json!({ "stream_video_id": "yt1" }));
    });
    let mut media_events = Vec::new();
    for _ in 0..3 {
        let ev = tokio::time::timeout(Duration::from_secs(3), media_sub.next())
            .await
            .expect("downloadProgress timeout")
            .expect("downloadProgress ended");
        assert!(ev.errors.is_empty(), "{:?}", ev.errors);
        media_events.push(
            ev.data.unwrap()["downloadProgress"]["event"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert_eq!(
        media_events,
        vec![
            "stream-progress",
            "stream-buffered",
            "stream-upgrade-available"
        ]
    );

    // 4. sync.playbackStateChanged: forwards `agent-tool-status` and `omni-agent-turn-meta`
    let mut sync_sub = engine.execute_stream(
        &desktop_ctx,
        GraphqlRequest {
            query: Some(
                r#"subscription {
                    playbackStateChanged {
                        event
                        device_id
                        payload_json
                        timestamp_ms
                    }
                }"#
                .to_owned(),
            ),
            ..Default::default()
        },
    );
    let h4 = Arc::clone(&handles);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        h4.emit_event(
            "agent-tool-status",
            json!({ "device_id": "desktop", "tool": "search_tracks" }),
        );
        h4.emit_event(
            "omni-agent-turn-meta",
            json!({ "device_id": "desktop", "session_id": "s-sub" }),
        );
    });
    let mut sync_events = Vec::new();
    for _ in 0..2 {
        let ev = tokio::time::timeout(Duration::from_secs(3), sync_sub.next())
            .await
            .expect("playbackStateChanged timeout")
            .expect("playbackStateChanged ended");
        assert!(ev.errors.is_empty(), "{:?}", ev.errors);
        sync_events.push(
            ev.data.unwrap()["playbackStateChanged"]["event"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert_eq!(sync_events, vec!["agent-tool-status", "omni-agent-turn-meta"]);
}

#[tokio::test]
async fn m3_sync_client_navigate_ui_normalizes_aliases_and_rejects_unknown_tab() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let mut rx = handles.subscribe_events();

    // 1. Singular alias `"artist"` normalizes to `"artists"` in response + `agent-navigate` payload.
    let res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { clientNavigateUi(tab: "artist", targetDeviceId: "desktop") { ok event targetDeviceId tab } }"#,
        None,
    )
    .await;
    assert_eq!(res["clientNavigateUi"]["ok"], true);
    assert_eq!(res["clientNavigateUi"]["tab"], "artists");
    assert_eq!(res["clientNavigateUi"]["targetDeviceId"], "desktop");

    let (ev_name, ev_payload) = rx.try_recv().expect("agent-navigate event emitted");
    assert_eq!(ev_name, "agent-navigate");
    assert_eq!(ev_payload["tab"], "artists");
    assert_eq!(ev_payload["target_device_id"], "desktop");

    // 2. Unknown tab `"nonexistent-view"` fails validation and emits NO `agent-navigate` event.
    let errs = gql_err(
        &engine,
        &desktop_ctx,
        r#"mutation { clientNavigateUi(tab: "nonexistent-view", targetDeviceId: "desktop") { ok tab } }"#,
        None,
    )
    .await;
    assert!(
        !errs.is_empty() && errs[0].message().contains("invalid tab"),
        "expected invalid tab validation error, got: {errs:?}"
    );
    assert!(
        rx.try_recv().is_err(),
        "invalid tab must NOT emit agent-navigate event"
    );
}

#[tokio::test]
async fn m3_sync_queue_eq_validation_and_library_favorite_event() {
    let (_dir, handles, engine) = setup_test_engine().await;
    handles
        .with_db_conn(|conn| {
            insert_sample_track(
                conn,
                "trk-fav-1",
                "I Want It That Way",
                "Backstreet Boys",
                "Millennium",
                "/music/bsb.mp3",
            );
            Ok(())
        })
        .expect("insert sample track");
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let mut rx = handles.subscribe_events();

    // 1. `clientQueueAction(add)` emits both singular `track` and array `tracks`.
    let q_add = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { clientQueueAction(action: "add", trackQuery: "Want It That Way", targetDeviceId: "desktop") { ok event targetDeviceId payload { action track { id title } tracks { id title } } } }"#,
        None,
    )
    .await;
    assert_eq!(q_add["clientQueueAction"]["ok"], true);
    assert_eq!(q_add["clientQueueAction"]["payload"]["track"]["id"], "trk-fav-1");
    assert_eq!(q_add["clientQueueAction"]["payload"]["tracks"][0]["id"], "trk-fav-1");
    let (ev_name, ev_payload) = rx.try_recv().expect("agent-queue-control emitted");
    assert_eq!(ev_name, "agent-queue-control");
    assert_eq!(ev_payload["track"]["id"], "trk-fav-1");
    assert_eq!(ev_payload["tracks"][0]["id"], "trk-fav-1");

    // 2. Non-existent track fails validation and emits NO event.
    let q_miss = gql_err(
        &engine,
        &desktop_ctx,
        r#"mutation { clientQueueAction(action: "add", trackQuery: "nonexistent-xyz", targetDeviceId: "desktop") { ok } }"#,
        None,
    )
    .await;
    assert!(!q_miss.is_empty() && q_miss[0].message().contains("no matching track"));
    assert!(rx.try_recv().is_err());

    // 3. `remove` & `reorder` succeed and emit `agent-queue-control`.
    let q_rm = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { clientQueueAction(action: "remove", position: 1, targetDeviceId: "desktop") { ok payload { action position } } }"#,
        None,
    )
    .await;
    assert_eq!(q_rm["clientQueueAction"]["payload"]["action"], "remove");
    assert_eq!(q_rm["clientQueueAction"]["payload"]["position"], 1);
    let (ev_rm, p_rm) = rx.try_recv().expect("remove event");
    assert_eq!(ev_rm, "agent-queue-control");
    assert_eq!(p_rm["position"], 1);

    let q_re = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { clientQueueAction(action: "reorder", from: 1, to: 2, targetDeviceId: "desktop") { ok payload { action from to } } }"#,
        None,
    )
    .await;
    assert_eq!(q_re["clientQueueAction"]["payload"]["from"], 1);
    assert_eq!(q_re["clientQueueAction"]["payload"]["to"], 2);
    let (ev_re, p_re) = rx.try_recv().expect("reorder event");
    assert_eq!(ev_re, "agent-queue-control");
    assert_eq!(p_re["from"], 1);
    assert_eq!(p_re["to"], 2);

    // 4. Invalid EQ `apply_preset` / `set_band` args fail validation cleanly.
    let eq_missing = gql_err(
        &engine,
        &desktop_ctx,
        r#"mutation { clientPlaybackAction(action: "apply_preset", targetDeviceId: "desktop") { ok } }"#,
        None,
    )
    .await;
    assert!(!eq_missing.is_empty() && eq_missing[0].message().contains("apply_preset requires"));

    let eq_oob = gql_err(
        &engine,
        &desktop_ctx,
        r#"mutation { clientPlaybackAction(action: "set_band", band: 99, gain: 2.0, targetDeviceId: "desktop") { ok } }"#,
        None,
    )
    .await;
    assert!(!eq_oob.is_empty() && eq_oob[0].message().contains("set_band requires"));

    // 5. `toggleFavorite` emits `agent-favorite-toggled` with authoritative `is_favorite`.
    let fav_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { toggleFavorite(trackId: "trk-fav-1") }"#,
        None,
    )
    .await;
    assert_eq!(fav_res["toggleFavorite"], true);
    let mut saw_fav_ev = false;
    while let Ok((ev, payload)) = rx.try_recv() {
        if ev == "agent-favorite-toggled"
            && payload["track_id"] == "trk-fav-1"
            && payload["is_favorite"] == true
        {
            saw_fav_ev = true;
        }
    }
    assert!(saw_fav_ev, "toggleFavorite must emit agent-favorite-toggled with authoritative boolean");
}

#[tokio::test]
async fn m19_add_tracks_to_playlist_batch_dedupe_and_undo() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "batch-t1", "Song 1", "Artist", "Album", "/tmp/b1.mp3");
            insert_sample_track(conn, "batch-t2", "Song 2", "Artist", "Album", "/tmp/b2.mp3");
            insert_sample_track(conn, "batch-t3", "Song 3", "Artist", "Album", "/tmp/b3.mp3");
            Ok(())
        })
        .expect("seed tracks");

    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { createPlaylist(name: "BSB Batch Test") { id name } }"#,
        None,
    )
    .await;
    let playlist_id = created["createPlaylist"]["id"].as_str().expect("playlist id").to_owned();

    // Pre-insert batch-t1 to test deduplication against existing rows + duplicate input entries
    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($pid: ID!, $tid: ID!) { addTrackToPlaylist(playlistId: $pid, trackId: $tid) }"#,
        Some(json!({ "pid": playlist_id, "tid": "batch-t1" })),
    )
    .await;

    let mut rx = handles.events_tx.subscribe();
    let batch_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($pid: ID!, $ids: [ID!]!) {
            addTracksToPlaylist(playlistId: $pid, trackIds: $ids) {
                ok playlist_id added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "pid": playlist_id, "ids": ["batch-t1", "batch-t2", "batch-t2", "batch-t3"] })),
    )
    .await;

    assert_eq!(batch_res["addTracksToPlaylist"]["ok"], true);
    assert_eq!(batch_res["addTracksToPlaylist"]["playlist_id"], playlist_id);
    assert_eq!(batch_res["addTracksToPlaylist"]["added_count"], 2);
    assert_eq!(batch_res["addTracksToPlaylist"]["skipped_count"], 1);
    assert_eq!(batch_res["addTracksToPlaylist"]["total_count"], 3);

    // Must emit playlist-updated once for the batch mutation
    let mut updated_events = 0usize;
    while let Ok((ev, _)) = rx.try_recv() {
        if ev == "playlist-updated" {
            updated_events += 1;
        }
    }
    assert_eq!(updated_events, 1, "addTracksToPlaylist must emit playlist-updated once");

    // Batch undo removes only batch-t2 and batch-t3, preserving pre-existing batch-t1
    handles
        .with_db_conn(|conn| {
            crate::agent::undo_last_action_with_conn(conn, None)?;
            Ok(())
        })
        .expect("undo batch add");

    let tracks_after_undo = gql(
        &engine,
        &desktop_ctx,
        r#"query($pid: ID!) { getPlaylistTracks(playlistId: $pid) { id } }"#,
        Some(json!({ "pid": playlist_id })),
    )
    .await;
    let remaining_ids: Vec<&str> = tracks_after_undo["getPlaylistTracks"]
        .as_array()
        .expect("tracks array")
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    assert_eq!(remaining_ids, vec!["batch-t1"]);
}

#[tokio::test]
async fn m19_client_room_action_rbac_validation_and_no_password_echo() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let write_ctx = ctx_for(&engine, &OmniCallerCtx::paired("peer-w", "write", ip()), true);
    let read_ctx = ctx_for(&engine, &OmniCallerCtx::paired("peer-r", "read", ip()), true);
    let play_ctx = ctx_for(&engine, &OmniCallerCtx::paired("peer-p", "playback", ip()), true);
    let guest_ctx = ctx_for(&engine, &OmniCallerCtx::guest(ip()), true);

    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { roomCreate(name: "Secret Room", visibility: "private", password: "top-secret-pw") { roomId } }"#,
        None,
    )
    .await;
    let room_id = created["roomCreate"]["roomId"].as_str().expect("roomId").to_owned();

    let mut rx = handles.events_tx.subscribe();

    // 1. write-tier federated peer targeting desktop succeeds and NEVER echoes password
    let ok_res = gql(
        &engine,
        &write_ctx,
        r#"mutation($rid: ID!) {
            clientRoomAction(action: "join", roomId: $rid, targetDeviceId: "desktop", autoPlay: true, password: "top-secret-pw") {
                ok event action roomId targetDeviceId autoPlay playbackSource
            }
        }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert_eq!(ok_res["clientRoomAction"]["ok"], true);
    assert_eq!(ok_res["clientRoomAction"]["event"], "agent-room-action");
    assert_eq!(ok_res["clientRoomAction"]["action"], "join");
    assert_eq!(ok_res["clientRoomAction"]["roomId"], room_id);
    assert_eq!(ok_res["clientRoomAction"]["targetDeviceId"], "desktop");
    assert_eq!(ok_res["clientRoomAction"]["autoPlay"], true);
    assert!(
        !ok_res.to_string().contains("top-secret-pw"),
        "clientRoomAction GraphQL response must never echo room password"
    );

    let mut saw_event = false;
    while let Ok((ev, payload)) = rx.try_recv() {
        if ev == "agent-room-action" {
            assert_eq!(payload["action"], "join");
            assert_eq!(payload["room_id"], room_id);
            assert_eq!(payload["target_device_id"], "desktop");
            assert_eq!(payload["auto_play"], true);
            assert_eq!(payload["admin_bypass"], true);
            assert!(
                payload.get("password").is_none(),
                "agent-room-action broadcast must never contain a password field"
            );
            assert!(
                !payload.to_string().contains("top-secret-pw"),
                "agent-room-action broadcast must never leak room password"
            );
            saw_event = true;
        }
    }
    assert!(saw_event, "clientRoomAction must emit agent-room-action event");

    // 1b. Non-admin self-target on private password-protected room enforces password and grants 1-time ticket
    let no_pw_errs = gql_err(
        &engine,
        &play_ctx,
        r#"mutation($rid: ID!) { clientRoomAction(action: "join", roomId: $rid, targetDeviceId: "peer-p") { ok } }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert!(!no_pw_errs.is_empty(), "non-admin join without password must fail");

    let bad_pw_errs = gql_err(
        &engine,
        &play_ctx,
        r#"mutation($rid: ID!) { clientRoomAction(action: "join", roomId: $rid, targetDeviceId: "peer-p", password: "wrong") { ok } }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert!(!bad_pw_errs.is_empty(), "non-admin join with wrong password must fail");

    let self_ok = gql(
        &engine,
        &play_ctx,
        r#"mutation($rid: ID!) {
            clientRoomAction(action: "join", roomId: $rid, targetDeviceId: "peer-p", password: "top-secret-pw") {
                ok event action roomId targetDeviceId
            }
        }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert_eq!(self_ok["clientRoomAction"]["ok"], true);
    assert!(!self_ok.to_string().contains("top-secret-pw"));

    let mut saw_self_ev = false;
    while let Ok((ev, payload)) = rx.try_recv() {
        if ev == "agent-room-action" && payload["target_device_id"] == "peer-p" {
            assert!(payload.get("password").is_none());
            assert!(!payload.to_string().contains("top-secret-pw"));
            saw_self_ev = true;
        }
    }
    assert!(saw_self_ev, "self-target join must emit event without password");

    // Subsequent roomJoin succeeds via 1-time verified ticket without re-sending password
    let ticket_join = gql(
        &engine,
        &play_ctx,
        r#"mutation($rid: ID!) { roomJoin(roomId: $rid, deviceId: "peer-p", deviceName: "Peer P") { role } }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert!(ticket_join["roomJoin"]["role"].as_str().is_some());

    // Ticket is 1-time: a second roomJoin without password is rejected again
    let reuse_errs = gql_err(
        &engine,
        &play_ctx,
        r#"mutation($rid: ID!) { roomJoin(roomId: $rid, deviceId: "peer-p", deviceName: "Peer P") { role } }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert!(!reuse_errs.is_empty(), "verified ticket must be single-use");

    // 2. read / playback / guest targeting "desktop" are rejected
    for (label, ctx) in [("read", &read_ctx), ("playback", &play_ctx), ("guest", &guest_ctx)] {
        let errs = gql_err(
            &engine,
            ctx,
            r#"mutation($rid: ID!) { clientRoomAction(action: "join", roomId: $rid, targetDeviceId: "desktop") { ok } }"#,
            Some(json!({ "rid": room_id })),
        )
        .await;
        assert!(
            !errs.is_empty(),
            "{label} caller must be rejected when targeting desktop"
        );
    }

    // 3. nonexistent roomId is rejected
    let missing_errs = gql_err(
        &engine,
        &desktop_ctx,
        r#"mutation { clientRoomAction(action: "join", roomId: "does-not-exist", targetDeviceId: "desktop") { ok } }"#,
        None,
    )
    .await;
    assert!(!missing_errs.is_empty(), "nonexistent roomId must fail");

    // 4. dry_run emits zero events
    let _ = rx.try_recv();
    let dry = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ clientRoomAction(action: "leave", roomId: "{room_id}", targetDeviceId: "desktop") {{ ok }} }}"#
                )),
                variables: serde_json::Map::new(),
                ..Default::default()
            },
        )
        .await;
    assert!(dry.errors.is_empty(), "leave action valid: {:?}", dry.errors);
    let mut emitted_after_leave = 0usize;
    while let Ok((ev, _)) = rx.try_recv() {
        if ev == "agent-room-action" {
            emitted_after_leave += 1;
        }
    }
    assert_eq!(emitted_after_leave, 1, "non-dry-run leave emits once");

    // Also invoke connector directly with dry_run: true to guarantee zero emitted events
    let sync_conn = super::sync::SyncConnector::new(Arc::clone(&handles));
    let mut req_args = prost_types::Struct::default();
    req_args.fields.insert(
        "action".to_owned(),
        prost_types::Value { kind: Some(prost_types::value::Kind::StringValue("join".to_owned())) },
    );
    req_args.fields.insert(
        "roomId".to_owned(),
        prost_types::Value { kind: Some(prost_types::value::Kind::StringValue(room_id.clone())) },
    );
    req_args.fields.insert(
        "targetDeviceId".to_owned(),
        prost_types::Value { kind: Some(prost_types::value::Kind::StringValue("desktop".to_owned())) },
    );
    let dry_resp = crate::gap_gateway::caller_ctx::scope_caller_ctx(
        OmniCallerCtx::desktop(ip()),
        sync_conn.mutate(
            gap_proto::ngc::v1::MutateRequest {
                operation: "clientRoomAction".to_owned(),
                arguments: Some(req_args),
                dry_run: true,
                ..Default::default()
            },
            CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5)),
        ),
    )
    .await
    .expect("dry_run clientRoomAction ok");
    assert!(dry_resp.dry_run_report.is_some());
    assert!(
        rx.try_recv().is_err(),
        "dry_run: true clientRoomAction must emit zero events"
    );
}

#[tokio::test]
async fn m19_get_playlists_query_filter_and_room_queue_dedupe_and_replace() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    handles
        .with_db_conn(|conn| {
            insert_sample_track(conn, "q-t1", "Song 1", "BSB", "Hits", "/tmp/q1.mp3");
            insert_sample_track(conn, "q-t2", "Song 2", "BSB", "Hits", "/tmp/q2.mp3");
            insert_sample_track(conn, "q-t3", "Song 3", "BSB", "Hits", "/tmp/q3.mp3");
            insert_sample_track(conn, "q-t4", "Song 4", "Chill", "Night", "/tmp/q4.mp3");
            Ok(())
        })
        .expect("seed tracks");

    let p1 = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { createPlaylist(name: "Backstreet Boys Greatest Hits", description: "Official 90s pop") { id } }"#,
        None,
    )
    .await["createPlaylist"]["id"]
        .as_str()
        .expect("p1 id")
        .to_owned();
    let p2 = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { createPlaylist(name: "Chill Acoustics", description: "Late night relax") { id } }"#,
        None,
    )
    .await["createPlaylist"]["id"]
        .as_str()
        .expect("p2 id")
        .to_owned();

    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($pid: ID!, $ids: [ID!]!) { addTracksToPlaylist(playlistId: $pid, trackIds: $ids) { ok } }"#,
        Some(json!({ "pid": p1, "ids": ["q-t1", "q-t2", "q-t3"] })),
    )
    .await;
    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($pid: ID!, $ids: [ID!]!) { addTracksToPlaylist(playlistId: $pid, trackIds: $ids) { ok } }"#,
        Some(json!({ "pid": p2, "ids": ["q-t4"] })),
    )
    .await;

    // 1. `getPlaylists(query: ...)` filters case-insensitively on name and description
    let all_pl = gql(&engine, &desktop_ctx, r#"query { getPlaylists { id name } }"#, None).await;
    assert_eq!(all_pl["getPlaylists"].as_array().expect("arr").len(), 2);

    let by_name = gql(
        &engine,
        &desktop_ctx,
        r#"query { getPlaylists(query: "backstreet") { id name } }"#,
        None,
    )
    .await;
    let by_name_ids: Vec<&str> = by_name["getPlaylists"]
        .as_array()
        .expect("arr")
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    assert_eq!(by_name_ids, vec![p1.as_str()]);

    let by_desc = gql(
        &engine,
        &desktop_ctx,
        r#"query { getPlaylists(query: "late night") { id name } }"#,
        None,
    )
    .await;
    let by_desc_ids: Vec<&str> = by_desc["getPlaylists"]
        .as_array()
        .expect("arr")
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    assert_eq!(by_desc_ids, vec![p2.as_str()]);

    // 2. Create room and verify `roomQueueAddBatch` deduplicates by default
    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { roomCreate(name: "Dedupe Station") { roomId memberToken } }"#,
        None,
    )
    .await;
    let room_id = created["roomCreate"]["roomId"].as_str().expect("roomId").to_owned();
    let member_token = created["roomCreate"]["memberToken"].as_str().expect("memberToken").to_owned();

    let batch_res = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String, $ids: [ID!]!) {
            roomQueueAddBatch(roomId: $rid, memberToken: $mt, trackIds: $ids) {
                ok added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "rid": room_id, "mt": member_token, "ids": ["q-t1", "q-t2", "q-t2"] })),
    )
    .await;
    assert_eq!(batch_res["roomQueueAddBatch"]["added_count"], 2);
    assert_eq!(batch_res["roomQueueAddBatch"]["skipped_count"], 1);
    assert_eq!(batch_res["roomQueueAddBatch"]["total_count"], 2);

    // 3. `roomQueueAddPlaylist` skips existing queued & preloaded playing tracks
    let pl_add_1 = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String, $pid: ID!) {
            roomQueueAddPlaylist(roomId: $rid, memberToken: $mt, playlistId: $pid) {
                ok added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "rid": room_id, "mt": member_token, "pid": p1 })),
    )
    .await;
    assert_eq!(pl_add_1["roomQueueAddPlaylist"]["added_count"], 1);
    assert_eq!(pl_add_1["roomQueueAddPlaylist"]["skipped_count"], 2);
    assert_eq!(pl_add_1["roomQueueAddPlaylist"]["total_count"], 3);

    // Calling again is completely idempotent
    let pl_add_2 = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String, $pid: ID!) {
            roomQueueAddPlaylist(roomId: $rid, memberToken: $mt, playlistId: $pid) {
                ok added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "rid": room_id, "mt": member_token, "pid": p1 })),
    )
    .await;
    assert_eq!(pl_add_2["roomQueueAddPlaylist"]["added_count"], 0);
    assert_eq!(pl_add_2["roomQueueAddPlaylist"]["skipped_count"], 3);
    assert_eq!(pl_add_2["roomQueueAddPlaylist"]["total_count"], 3);

    // 4. `replace: true` while paused/preloaded clears queue + preloaded track and loads new playlist
    let rep_paused = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String, $pid: ID!) {
            roomQueueAddPlaylist(roomId: $rid, memberToken: $mt, playlistId: $pid, replace: true) {
                ok added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "rid": room_id, "mt": member_token, "pid": p2 })),
    )
    .await;
    assert_eq!(rep_paused["roomQueueAddPlaylist"]["added_count"], 1);
    assert_eq!(rep_paused["roomQueueAddPlaylist"]["skipped_count"], 0);
    assert_eq!(rep_paused["roomQueueAddPlaylist"]["total_count"], 1);

    let room_after_paused_replace = gql(
        &engine,
        &desktop_ctx,
        r#"query($rid: ID!) { roomGet(roomId: $rid) { playback { trackId is_playing queue { track_id } } } }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert_eq!(room_after_paused_replace["roomGet"]["playback"]["trackId"], "q-t4");

    // 5. While actively playing, `replace: true` preserves playing track and replaces queue cleanly
    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String) { roomPlay(roomId: $rid, memberToken: $mt) { ok } }"#,
        Some(json!({ "rid": room_id, "mt": member_token })),
    )
    .await;

    let rep_playing = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String, $pid: ID!) {
            roomQueueAddPlaylist(roomId: $rid, memberToken: $mt, playlistId: $pid, replace: true) {
                ok added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "rid": room_id, "mt": member_token, "pid": p1 })),
    )
    .await;
    assert_eq!(rep_playing["roomQueueAddPlaylist"]["added_count"], 3);
    assert_eq!(rep_playing["roomQueueAddPlaylist"]["skipped_count"], 0);
    assert_eq!(rep_playing["roomQueueAddPlaylist"]["total_count"], 3);

    let room_playing = gql(
        &engine,
        &desktop_ctx,
        r#"query($rid: ID!) { roomGet(roomId: $rid) { playback { trackId is_playing } } }"#,
        Some(json!({ "rid": room_id })),
    )
    .await;
    assert_eq!(room_playing["roomGet"]["playback"]["trackId"], "q-t4");
    assert_eq!(room_playing["roomGet"]["playback"]["is_playing"], true);

    // 6. `deduplicate: false` explicitly opts out for `roomQueueAddBatch`
    let allow_dup = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($rid: ID!, $mt: String, $ids: [ID!]!) {
            roomQueueAddBatch(roomId: $rid, memberToken: $mt, trackIds: $ids, deduplicate: false) {
                ok added_count skipped_count total_count
            }
        }"#,
        Some(json!({ "rid": room_id, "mt": member_token, "ids": ["q-t4", "q-t4"] })),
    )
    .await;
    assert_eq!(allow_dup["roomQueueAddBatch"]["added_count"], 2);
    assert_eq!(allow_dup["roomQueueAddBatch"]["skipped_count"], 0);
    assert_eq!(allow_dup["roomQueueAddBatch"]["total_count"], 5);
}

#[tokio::test]
async fn lyrics_v2_save_metadata_fetch_and_clear_over_graphql() {
    let (_dir, _handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    // 1. Save lyrics with full matched metadata & lrclibId
    let saved = gql(
        &engine,
        &desktop_ctx,
        r#"mutation {
            saveTrackLyrics(
                trackId: "trk-lyr-v2",
                title: "Gareth Gates - Anyone Of Us (Stupid Mistake)",
                artist: "GarethGatesOfficial",
                lrcContent: "[00:10.00] I've been letting you down",
                source: "lrclib",
                matchedTitle: "Anyone Of Us (Stupid Mistake)",
                matchedArtist: "Gareth Gates",
                lrclibId: 15352285
            )
        }"#,
        None,
    )
    .await;
    assert_eq!(saved["saveTrackLyrics"], true);

    // 2. Fetch back from Tier 2 SQLite with matched metadata + matcherVersion == 2
    let fetched = gql(
        &engine,
        &desktop_ctx,
        r#"query {
            fetchLyrics(
                title: "Gareth Gates - Anyone Of Us (Stupid Mistake)",
                artist: "GarethGatesOfficial",
                trackId: "trk-lyr-v2"
            ) {
                id trackName artistName syncedLyrics source matcherVersion
            }
        }"#,
        None,
    )
    .await;
    assert_eq!(fetched["fetchLyrics"]["id"], 15352285);
    assert_eq!(fetched["fetchLyrics"]["trackName"], "Anyone Of Us (Stupid Mistake)");
    assert_eq!(fetched["fetchLyrics"]["artistName"], "Gareth Gates");
    assert_eq!(fetched["fetchLyrics"]["source"], "lrclib");
    assert_eq!(fetched["fetchLyrics"]["matcherVersion"], 2);

    // 3. Clear lyrics via `saveTrackLyrics(clear: true)`
    let cleared = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { saveTrackLyrics(trackId: "trk-lyr-v2", clear: true) }"#,
        None,
    )
    .await;
    assert_eq!(cleared["saveTrackLyrics"], true);

    // 4. Confirm deleted from DB (no network call because includeWebFallback: false is tested with non-single)
    let gone = _handles
        .with_db_reader(|conn| crate::db::get_track_lyrics(conn, "trk-lyr-v2").map_err(|e| e.to_string()))
        .unwrap();
    assert!(gone.is_none(), "saveTrackLyrics(clear: true) must delete row from track_lyrics");
}

#[tokio::test]
async fn audio_save_and_delete_eq_preset_emit_custom_presets_changed_and_stream_via_library_updated() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let lib_conn = super::library::LibraryConnector::new(Arc::clone(&handles));
    let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
    let cancel = scope.cancel.clone();
    let mut rx = handles.subscribe_events();
    let mut stream = lib_conn
        .subscribe(
            gap_proto::ngc::v1::SubscribeRequest {
                operation: "library.libraryUpdated".to_owned(),
                ..Default::default()
            },
            scope,
        )
        .await
        .unwrap();

    let saved = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { saveEqPreset(name: "RT-Test-Preset", gains: [2,1,0,0,0,0,0,0,1,2]) }"#,
        None,
    )
    .await;
    assert_eq!(saved["saveEqPreset"], true);

    let (ev_name, ev_payload) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev_name, "custom_presets_changed");
    assert_eq!(ev_payload["action"], "save");
    let preset_id = ev_payload["id"].as_str().expect("preset id").to_owned();

    let streamed_save = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let sm_save = super::prost_struct_to_map(streamed_save.payload.as_ref());
    assert_eq!(
        sm_save.get("event").and_then(Value::as_str),
        Some("custom_presets_changed")
    );

    let deleted = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($id: ID!) { deleteEqPreset(id: $id) }"#,
        Some(json!({ "id": preset_id })),
    )
    .await;
    assert_eq!(deleted["deleteEqPreset"], true);

    let (del_ev, del_payload) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(del_ev, "custom_presets_changed");
    assert_eq!(del_payload["action"], "delete");

    let streamed_del = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let sm_del = super::prost_struct_to_map(streamed_del.payload.as_ref());
    assert_eq!(
        sm_del.get("event").and_then(Value::as_str),
        Some("custom_presets_changed")
    );
    cancel.cancel();
}

#[tokio::test]
async fn media_insert_stream_track_emits_library_updated_and_invalidates_library_cache() {
    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().expect("create TempDir");
    let handles = OmniRuntimeHandles::for_test(dir.path()).expect("init headless runtime");
    let stores = OmniGapStores::open_default(dir.path().join("gap")).expect("open gap stores");
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch OmniGapEngine");
    engine
        .set_response_cache_config(gap_transport::ResponseCacheConfig::enabled_default())
        .expect("enable response cache");
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let mut rx = handles.subscribe_events();

    // Warm library.searchTracks cache (initially empty)
    let before = gql(
        &engine,
        &desktop_ctx,
        r#"query { searchTracks(query: "Realtime") { id title } }"#,
        None,
    )
    .await;
    assert_eq!(before["searchTracks"].as_array().unwrap().len(), 0);

    let inserted = gql(
        &engine,
        &desktop_ctx,
        r#"mutation {
            insertStreamTrack(track: {
                video_id: "rt-vid-001",
                title: "Realtime Track",
                artist: "Test Artist",
                duration: 180,
                thumbnail_url: ""
            }) {
                id
                video_id
            }
        }"#,
        None,
    )
    .await;
    assert!(inserted["insertStreamTrack"]["id"].is_string());

    let (ev_name, ev_payload) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev_name, "library-updated");
    assert_eq!(ev_payload["reason"], "stream_track_inserted");
    assert_eq!(ev_payload["video_id"], "rt-vid-001");

    // Cross-branch invalidation must prevent stale cached empty search results.
    let after = gql(
        &engine,
        &desktop_ctx,
        r#"query { searchTracks(query: "Realtime") { id title } }"#,
        None,
    )
    .await;
    let rows = after["searchTracks"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["title"], "Realtime Track");
}

#[tokio::test]
async fn rooms_create_emits_room_created_over_room_events() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let rooms_conn = super::rooms::RoomsConnector::new(Arc::clone(&handles));
    let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
    let cancel = scope.cancel.clone();
    let mut stream = rooms_conn
        .subscribe(
            gap_proto::ngc::v1::SubscribeRequest {
                operation: "rooms.roomEvents".to_owned(),
                ..Default::default()
            },
            scope,
        )
        .await
        .unwrap();

    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { roomCreate(name: "RT Lobby Room") { roomId } }"#,
        None,
    )
    .await;
    let rid = created["roomCreate"]["roomId"].as_str().expect("roomId");

    let ev = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let map = super::prost_struct_to_map(ev.payload.as_ref());
    assert_eq!(map.get("event").and_then(Value::as_str), Some("room-created"));
    assert_eq!(map.get("roomId").and_then(Value::as_str), Some(rid));
    cancel.cancel();
}

#[tokio::test]
async fn librarian_memory_chat_and_undo_emit_sanitized_realtime_events() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let sync_conn = super::sync::SyncConnector::new(Arc::clone(&handles));
    let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
    let cancel = scope.cancel.clone();
    let mut rx = handles.subscribe_events();
    let mut stream = sync_conn
        .subscribe(
            gap_proto::ngc::v1::SubscribeRequest {
                operation: "sync.playbackStateChanged".to_owned(),
                ..Default::default()
            },
            scope,
        )
        .await
        .unwrap();

    let mem = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { addAgentMemory(memoryType: "preference", content: "top-secret-memory-text") { ok id } }"#,
        None,
    )
    .await;
    let mem_id = mem["addAgentMemory"]["id"].as_str().unwrap().to_owned();

    let (ev1, p1) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev1, "agent-memories-changed");
    assert_eq!(p1, json!({ "action": "add" }));
    assert!(!p1.to_string().contains("top-secret-memory-text"));

    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation($id: ID!) { deleteAgentMemory(id: $id) { ok } }"#,
        Some(json!({ "id": mem_id })),
    )
    .await;
    let (ev2, p2) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev2, "agent-memories-changed");
    assert_eq!(p2, json!({ "action": "delete" }));

    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { learnReasoning(problem: "p", solution: "s") { ok } }"#,
        None,
    )
    .await;
    let (ev3, p3) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev3, "agent-memories-changed");
    assert_eq!(p3, json!({ "action": "learn" }));

    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { saveAgentMessage(sessionId: "priv-sess-99", content: "hello-secret-msg") { ok } }"#,
        None,
    )
    .await;
    let (ev4, p4) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev4, "agent-chat-sessions-changed");
    assert_eq!(p4, json!({ "action": "message" }));
    assert!(!p4.to_string().contains("priv-sess-99"));
    assert!(!p4.to_string().contains("hello-secret-msg"));

    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { deleteChatSession(sessionId: "priv-sess-99") { ok } }"#,
        None,
    )
    .await;
    let (ev5, p5) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev5, "agent-chat-sessions-changed");
    assert_eq!(p5, json!({ "action": "delete" }));
    assert!(!p5.to_string().contains("priv-sess-99"));

    // Confirm first 5 events all streamed through sync.playbackStateChanged
    for expected in [
        "agent-memories-changed",
        "agent-memories-changed",
        "agent-memories-changed",
        "agent-chat-sessions-changed",
        "agent-chat-sessions-changed",
    ] {
        let ev = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let map = super::prost_struct_to_map(ev.payload.as_ref());
        assert_eq!(map.get("event").and_then(Value::as_str), Some(expected));
    }

    // Create a playlist so undo_log has a playlist_create entry, then undo via librarian.undoLastAgentAction
    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { createPlaylist(name: "Undoable RT Playlist") { id } }"#,
        None,
    )
    .await;
    // Drain playlist-updated + playlists_changed from createPlaylist
    let _ = rx.recv().await.unwrap();
    let _ = rx.recv().await.unwrap();

    let _ = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { undoLastAgentAction { message } }"#,
        None,
    )
    .await;
    let mut saw_events = Vec::new();
    for _ in 0..4 {
        let (ev, _) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        saw_events.push(ev);
    }
    assert!(saw_events.contains(&"playlists_changed".to_owned()), "got {saw_events:?}");
    assert!(saw_events.contains(&"playlist-updated".to_owned()), "got {saw_events:?}");
    assert!(saw_events.contains(&"library-updated".to_owned()), "got {saw_events:?}");
    assert!(saw_events.contains(&"metadata_fixed".to_owned()), "got {saw_events:?}");
    cancel.cancel();
}

#[tokio::test]
async fn system_settings_mutations_emit_section_only_without_secrets() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let sync_conn = super::sync::SyncConnector::new(Arc::clone(&handles));
    let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
    let cancel = scope.cancel.clone();
    let mut stream = sync_conn
        .subscribe(
            gap_proto::ngc::v1::SubscribeRequest {
                operation: "sync.playbackStateChanged".to_owned(),
                ..Default::default()
            },
            scope,
        )
        .await
        .unwrap();

    let updated = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { setAgentSettings(agentModel: "ollama/gemma4:31b-cloud") { agent_model } }"#,
        None,
    )
    .await;
    assert_eq!(updated["setAgentSettings"]["agent_model"], "ollama/gemma4:31b-cloud");

    let ev = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let map = super::prost_struct_to_map(ev.payload.as_ref());
    assert_eq!(
        map.get("event").and_then(Value::as_str),
        Some("system-settings-changed")
    );
    let raw_payload = map.get("payload_json").and_then(Value::as_str).unwrap();
    let parsed: Value = serde_json::from_str(raw_payload).unwrap();
    assert_eq!(parsed, json!({ "section": "agent_settings" }));
    assert!(!raw_payload.contains("gemma4"));
    cancel.cancel();
}

#[tokio::test]
async fn playlist_update_preserves_omitted_fields_and_rejects_bad_cover_or_empty_patch() {
    let (_dir, _handles, engine) = setup_test_engine().await;
    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);

    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { createPlaylist(name: "Ava Max", description: "Best hits", coverUrl: "asset://localhost/covers/initial.jpg") { id name description cover_url } }"#,
        None,
    )
    .await;
    let pid = created["createPlaylist"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["createPlaylist"]["cover_url"], "asset://localhost/covers/initial.jpg");

    // Name-only patch preserves description and cover_url.
    let name_only = gql(
        &engine,
        &desktop_ctx,
        &format!(r#"mutation {{ updatePlaylist(id: "{pid}", name: "Ava Max Hits") }}"#),
        None,
    )
    .await;
    assert_eq!(name_only["updatePlaylist"], true);
    let pls = gql(&engine, &desktop_ctx, "query { getPlaylists { id name description cover_url } }", None).await;
    let row = pls["getPlaylists"].as_array().unwrap().iter().find(|p| p["id"] == pid).unwrap();
    assert_eq!(row["name"], "Ava Max Hits");
    assert_eq!(row["description"], "Best hits");
    assert_eq!(row["cover_url"], "asset://localhost/covers/initial.jpg");

    // Cover-only patch preserves name and description.
    let cover_only = gql(
        &engine,
        &desktop_ctx,
        &format!(r#"mutation {{ updatePlaylist(id: "{pid}", coverUrl: "asset://localhost/covers/new.png") }}"#),
        None,
    )
    .await;
    assert_eq!(cover_only["updatePlaylist"], true);
    let pls2 = gql(&engine, &desktop_ctx, "query { getPlaylists { id name description cover_url } }", None).await;
    let row2 = pls2["getPlaylists"].as_array().unwrap().iter().find(|p| p["id"] == pid).unwrap();
    assert_eq!(row2["name"], "Ava Max Hits");
    assert_eq!(row2["description"], "Best hits");
    assert_eq!(row2["cover_url"], "asset://localhost/covers/new.png");

    // Prose snippet is rejected as coverUrl.
    let bad_cover = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ updatePlaylist(id: "{pid}", coverUrl: "Ava Max Album Covers: HD artwork") }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert!(!bad_cover.errors.is_empty(), "prose snippet must be rejected as coverUrl");

    // Empty patch is rejected.
    let empty_patch = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(r#"mutation {{ updatePlaylist(id: "{pid}") }}"#)),
                ..Default::default()
            },
        )
        .await;
    assert!(!empty_patch.errors.is_empty(), "empty patch must be rejected");

    // Missing playlist is rejected.
    let missing_pl = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(r#"mutation { updatePlaylist(id: "does-not-exist", name: "X") }"#.to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert!(!missing_pl.errors.is_empty(), "missing playlist must be rejected");
}

#[tokio::test]
async fn remote_guest_ai_room_request_add_uses_out_of_band_member_token_and_enforces_approval() {
    let (_dir, handles, engine) = setup_test_engine().await;
    let engine = Arc::new(engine);
    handles
        .with_db_conn(|conn| {
            insert_sample_track(
                conn,
                "trk-golden-1",
                "Golden",
                "HUNTR/X",
                "KPop Demon Hunters",
                "/tmp/golden.mp3",
            );
            Ok(())
        })
        .unwrap();

    let desktop_ctx = ctx_for(&engine, &OmniCallerCtx::desktop(ip()), false);
    let created = gql(
        &engine,
        &desktop_ctx,
        r#"mutation { roomCreate(name: "Cosmos Station", isPinned: true, requestPolicy: "approval") { room_id } }"#,
        None,
    )
    .await;
    let room_id = created["roomCreate"]["room_id"]
        .as_str()
        .expect("room_id")
        .to_owned();

    let guest_human_ctx = ctx_for(
        &engine,
        &OmniCallerCtx::paired("guest-phone-1", "read", ip()),
        false,
    );
    let joined = gql(
        &engine,
        &guest_human_ctx,
        r#"mutation J($r: ID!) { roomJoin(roomId: $r, deviceId: "guest-phone-1", deviceName: "Phone") { role member_token } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    let member_tok = joined["roomJoin"]["member_token"]
        .as_str()
        .expect("member_token")
        .to_owned();

    // Debug formatting MUST redact room_member_token.
    let mut guest_with_tok = OmniCallerCtx::paired("guest-phone-1", "read", ip());
    guest_with_tok.room_member_token = Some(member_tok.clone());
    assert!(
        !format!("{guest_with_tok:?}").contains(&member_tok),
        "OmniCallerCtx Debug output must redact room_member_token"
    );
    assert!(format!("{guest_with_tok:?}").contains("[REDACTED]"));

    // 1. Remote guest AI WITHOUT out-of-band member token -> GAP_FORBIDDEN.
    let guest_ai_no_tok = OmniCallerCtx::paired("guest-phone-1", "read", ip());
    let (no_tok_out, _) = crate::agent::execute_gap_meta_tool(
        "gap_mutate",
        &json!({
            "query": format!(
                r#"mutation {{ roomRequestAdd(roomId: "{room_id}", trackId: "trk-golden-1", note: "please") {{ status request_id }} }}"#
            )
        }),
        &engine,
        &handles,
        &guest_ai_no_tok,
        false,
        "sess-guest-room-1",
    )
    .await;
    assert!(
        no_tok_out.contains("GAP_FORBIDDEN"),
        "expected GAP_FORBIDDEN without member token, got: {no_tok_out}"
    );

    // 2. Remote guest AI WITH wrong out-of-band member token -> GAP_FORBIDDEN.
    let mut guest_ai_bad_tok = OmniCallerCtx::paired("guest-phone-1", "read", ip());
    guest_ai_bad_tok.room_member_token = Some("wrong-member-token".to_owned());
    let (bad_tok_out, _) = crate::agent::execute_gap_meta_tool(
        "gap_mutate",
        &json!({
            "query": format!(
                r#"mutation {{ roomRequestAdd(roomId: "{room_id}", trackId: "trk-golden-1", note: "please") {{ status request_id }} }}"#
            )
        }),
        &engine,
        &handles,
        &guest_ai_bad_tok,
        false,
        "sess-guest-room-2",
    )
    .await;
    assert!(
        bad_tok_out.contains("GAP_FORBIDDEN"),
        "expected GAP_FORBIDDEN with wrong member token, got: {bad_tok_out}"
    );

    // 3. Remote guest AI WITH valid out-of-band member token -> pending request succeeds.
    let (ok_out, _) = crate::agent::execute_gap_meta_tool(
        "gap_mutate",
        &json!({
            "query": format!(
                r#"mutation {{ roomRequestAdd(roomId: "{room_id}", trackId: "trk-golden-1", note: "Đề xuất bài Golden") {{ status request_id }} }}"#
            )
        }),
        &engine,
        &handles,
        &guest_with_tok,
        false,
        "sess-guest-room-3",
    )
    .await;
    let ok_val: Value = serde_json::from_str(&ok_out).expect("parse roomRequestAdd JSON");
    assert_eq!(ok_val["data"]["roomRequestAdd"]["status"], "pending", "got: {ok_out}");
    let req_id = ok_val["data"]["roomRequestAdd"]["request_id"]
        .as_str()
        .expect("request_id");
    assert!(!req_id.is_empty());

    let listed = gql(
        &engine,
        &desktop_ctx,
        r#"query L($r: ID!) { roomRequestList(roomId: $r) { id track_id } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    assert!(
        listed["roomRequestList"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == req_id && r["track_id"] == "trk-golden-1"),
        "created request must appear in roomRequestList: {listed}"
    );

    // 4. `read` listener cannot see or call `roomQueueAdd` (hidden by Cedar or forbidden).
    let (queue_denied, _) = crate::agent::execute_gap_meta_tool(
        "gap_mutate",
        &json!({
            "query": format!(
                r#"mutation {{ roomQueueAdd(roomId: "{room_id}", trackId: "trk-golden-1") {{ ok }} }}"#
            )
        }),
        &engine,
        &handles,
        &guest_with_tok,
        false,
        "sess-guest-room-4",
    )
    .await;
    assert!(
        queue_denied.contains("GAP_FORBIDDEN") || queue_denied.contains("GAP_UNKNOWN_FIELD"),
        "read listener MUST NOT bypass approval policy via roomQueueAdd, got: {queue_denied}"
    );

    // 5. `playback` listener with valid out-of-band token CAN submit `roomRequestAdd` (`pending`)
    //    but STILL hits `GAP_FORBIDDEN` on `roomQueueAdd` in an `approval` room.
    let pb_human_ctx = ctx_for(
        &engine,
        &OmniCallerCtx::paired("listener-pb-1", "playback", ip()),
        false,
    );
    let pb_joined = gql(
        &engine,
        &pb_human_ctx,
        r#"mutation J($r: ID!) { roomJoin(roomId: $r, deviceId: "listener-pb-1", deviceName: "Phone PB") { role member_token } }"#,
        Some(json!({ "r": room_id })),
    )
    .await;
    let pb_tok = pb_joined["roomJoin"]["member_token"]
        .as_str()
        .expect("pb member_token")
        .to_owned();
    let mut pb_ai = OmniCallerCtx::paired("listener-pb-1", "playback", ip());
    pb_ai.room_member_token = Some(pb_tok);

    let (pb_req_out, _) = crate::agent::execute_gap_meta_tool(
        "gap_mutate",
        &json!({
            "query": format!(
                r#"mutation {{ roomRequestAdd(roomId: "{room_id}", trackId: "trk-golden-1", note: "PB request") {{ status request_id }} }}"#
            )
        }),
        &engine,
        &handles,
        &pb_ai,
        false,
        "sess-pb-room-1",
    )
    .await;
    let pb_req_val: Value = serde_json::from_str(&pb_req_out).expect("parse pb roomRequestAdd");
    assert_eq!(pb_req_val["data"]["roomRequestAdd"]["status"], "upvoted", "got: {pb_req_out}");
    assert_eq!(pb_req_val["data"]["roomRequestAdd"]["request_id"], req_id);

    let (pb_queue_denied, _) = crate::agent::execute_gap_meta_tool(
        "gap_mutate",
        &json!({
            "query": format!(
                r#"mutation {{ roomQueueAdd(roomId: "{room_id}", trackId: "trk-golden-1") {{ ok }} }}"#
            )
        }),
        &engine,
        &handles,
        &pb_ai,
        false,
        "sess-pb-room-2",
    )
    .await;
    assert!(
        pb_queue_denied.contains("GAP_FORBIDDEN")
            || pb_queue_denied.contains("Only owner or DJ can add to queue"),
        "playback listener MUST NOT bypass approval policy on roomQueueAdd, got: {pb_queue_denied}"
    );
}




