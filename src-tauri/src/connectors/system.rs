//! `system` GAP Connector (`TrustTier::T0`, 21 operations).
//!
//! Manages authentication introspection (`getAuthInfo` reading verified `OMNI_CALLER_CTX`),
//! LAN/Guest server sharing (`getServerInfo`, `setLanAccess`, `setGuestAccess`, `rotateGuestToken`,
//! `openWebUi`), device pairing (`startPairingCmd`, `listPairedDevicesCmd`, `revokePairedDeviceCmd`),
//! keychain secrets (`setApiKey`, `hasApiKey`, `clearApiKey`), agent settings & System-1 daemon
//! (`getAgentSettings`, `setAgentSettings`, `getSystemOneStatus`, `setSystemOneEnabled`), and OS/window
//! integrations (`setMiniPlayer`, `updateOsMetadata`, `updateOsPlaybackState`, `getPendingDeepLink`,
//! `installSiriShortcut`).

use std::sync::Arc;

use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, MutateRequest, MutateResponse, OpKind as ProtoOpKind,
    Protocol, QueryRequest, QueryResponse, SideEffectHint,
};
use serde_json::{Value, json};

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_bool, arg_i32, arg_str, caller_meta_and_sanitize,
    describe_ok, ex, mutate_dry_run_ok, mutate_ok, ngc_forbidden, ngc_from_domain_err, ngc_invalid,
    ok_scalar_stream, ok_single_object_stream, op_desc, prost_struct_to_map, req_bool, req_str,
    strip_branch,
};

const NGC_HTTP_PATH: &str = "/gap/ngc/v1";
const NGC_GRPC_PATH: &str = "/gap.ngc.v1.Connector";

const SDL: &str = r#"
type AuthInfo {
    permission: String!
    is_guest: Boolean!
}

type AgentSettings {
    agent_model: String!
    api_base_url: String!
    lan_access: Boolean!
    system_one_url: String
    system_one_provider: String!
    system_one_model: String
    use_system_one: Boolean!
    fast_agent_model: String
    gap_response_cache_enabled: Boolean!
    gap_local_ipc_enabled: Boolean
    gap_offline_lan_pqc_enabled: Boolean
    gap_offline_lan_port: Int
    guest_access_enabled: Boolean!
    federation_inbound_enabled: Boolean!
    youtube_browser_cookies: Boolean
}

type ServerInfo {
    port: Int!
    token: String!
    url: String!
    lan: Boolean!
    lanEnabled: Boolean!
    lanPending: Boolean!
    lanIp: String
    guestEnabled: Boolean!
    guestToken: String!
    guestLanUrl: String
    lanUrl: String
    federation_inbound_enabled: Boolean!
    ngc_http_path: String
    ngc_grpc_path: String
}

type PairedDevice {
    id: ID!
    name: String!
    token_hash: String!
    permission_level: String!
    created_at: Int!
    last_seen_at: Int
}

type PairedDevicesResult {
    devices: [PairedDevice!]!
}

type OllamaModelInfo {
    name: String!
    family: String
    size_bytes: Float
    capabilities: [String!]!
}

type SystemOneStatus {
    enabled: Boolean!
    reachable: Boolean!
    installed: Boolean!
    url: String!
    provider: String!
    effective_provider: String!
    model: String!
    effective_model: String!
    has_api_key: Boolean!
    ollama_reachable: Boolean!
    ollama_decision_models: [OllamaModelInfo!]!
    laya_daemon_installed: Boolean!
    latency_ms: Int
    error_detail: String
}

type PairingSessionInfo {
    session_id: ID!
    code: String!
    expires_in_seconds: Int!
}

type SystemAck {
    ok: Boolean!
    id: ID
    mini: Boolean
    playing: Boolean
}

type FederationStatus {
    inbound_enabled: Boolean!
    node_id: String!
    max_hops: Int!
    http_path: String!
    grpc_path: String!
    peer_token_configured: Boolean!
    peer_token: String
    local_ipc_enabled: Boolean!
    local_ipc_endpoint: String
    ngc_peer_uds_enabled: Boolean!
    ngc_peer_uds_endpoint: String
    offline_lan_enabled: Boolean!
    offline_lan_endpoint: String
    offline_lan_node_id: String
    offline_lan_fingerprint: String
    offline_lan_paired_peers: Int!
    a2a_pqc_signed: Boolean!
}

type Query {
    getAuthInfo: AuthInfo!
    getAgentSettings: AgentSettings!
    getServerInfo: ServerInfo!
    listPairedDevicesCmd: PairedDevicesResult!
    hasApiKey: Boolean!
    getSystemOneStatus(probe: Boolean): SystemOneStatus!
    getPendingDeepLink: String
    getFederationStatus: FederationStatus!
}

type Mutation {
    setAgentSettings(
        agentModel: String,
        agent_model: String,
        apiBaseUrl: String,
        api_base_url: String,
        fastAgentModel: String,
        fast_agent_model: String,
        gapResponseCacheEnabled: Boolean,
        gap_response_cache_enabled: Boolean,
        gapLocalIpcEnabled: Boolean,
        gap_local_ipc_enabled: Boolean,
        gapOfflineLanPqcEnabled: Boolean,
        gap_offline_lan_pqc_enabled: Boolean,
        gapOfflineLanPort: Int,
        gap_offline_lan_port: Int,
        youtubeBrowserCookies: Boolean,
        youtube_browser_cookies: Boolean
    ): AgentSettings!

    revokePairedDeviceCmd(id: ID!): SystemAck!

    openWebUi(target: String): String!

    setLanAccess(enabled: Boolean!): Boolean!

    setGuestAccess(enabled: Boolean!): Boolean!

    rotateGuestToken: String!

    startPairingCmd(
        permissionLevel: String,
        permission_level: String,
        deviceName: String,
        device_name: String
    ): PairingSessionInfo!

    setApiKey(key: String, apiKey: String, api_key: String): SystemAck!

    clearApiKey: SystemAck!

    setSystemOneEnabled(
        enabled: Boolean!,
        provider: String,
        model: String,
        systemOneUrl: String,
        system_one_url: String,
        apiKey: String,
        api_key: String,
        clearApiKey: Boolean,
        clear_api_key: Boolean
    ): Boolean!

    setMiniPlayer(mini: Boolean, enabled: Boolean): SystemAck!

    updateOsMetadata(
        title: String!,
        artist: String!,
        album: String,
        coverUrl: String,
        cover_url: String
    ): SystemAck!

    updateOsPlaybackState(playing: Boolean, isPlaying: Boolean, is_playing: Boolean): SystemAck!

    installSiriShortcut: String!

    setFederationInboundEnabled(enabled: Boolean!): FederationStatus!

    rotateFederationPeerToken: FederationStatus!
}
"#;

pub fn compensation_map() -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    map.insert("setApiKey".to_owned(), "system.clearApiKey".to_owned());
    map
}

pub struct SystemConnector {
    handles: Arc<OmniRuntimeHandles>,
}

impl SystemConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self { handles }
    }

    fn require_desktop(meta: &CallerMeta, op: &str) -> Result<(), gap_core::error::NgcErrorInfo> {
        if meta.is_desktop_ipc {
            Ok(())
        } else {
            Err(ngc_forbidden(format!(
                "`system.{op}` is restricted to host:desktop callers"
            )))
        }
    }

    fn resolve_federation_inbound(&self, settings: &crate::app_settings::AgentSettings) -> bool {
        if self.handles.has_federation_inbound_state() {
            self.handles.is_federation_inbound_enabled()
        } else {
            crate::app_settings::resolve_federation_inbound_enabled(settings)
        }
    }

    fn current_federation_inbound_enabled(&self) -> bool {
        if self.handles.has_federation_inbound_state() {
            self.handles.is_federation_inbound_enabled()
        } else {
            let settings = crate::app_settings::load_in_dir(&self.handles.app_data_dir());
            crate::app_settings::resolve_federation_inbound_enabled(&settings)
        }
    }

    fn current_federation_peer_token(&self) -> Option<String> {
        self.handles.federation_peer_token().or_else(|| {
            crate::app_settings::load_federation_peer_token_if_present_in_dir(
                &self.handles.app_data_dir(),
            )
        })
    }

    fn register_gap_secret(&self, secret: &str) {
        if let Ok(guard) = self.handles.gap_engine.read() {
            if let Some(weak) = guard.as_ref() {
                if let Some(engine) = weak.upgrade() {
                    engine.register_secret(secret);
                }
            }
        }
    }

    fn federation_status_value(&self, meta: &CallerMeta) -> Value {
        let inbound_enabled = self.current_federation_inbound_enabled();
        let token = self.current_federation_peer_token();
        let peer_token_configured = token.as_deref().is_some_and(|t| !t.is_empty());
        let peer_token = if meta.is_desktop_ipc {
            token.filter(|t| !t.is_empty())
        } else {
            None
        };
        let eng = self.handles.gap_engine();
        let transport_snap = eng.as_ref().and_then(|e| e.transport_modes_status());
        let lan_summary = eng.as_ref().and_then(|e| e.offline_lan_identity_summary());
        let local_ipc_enabled = transport_snap
            .as_ref()
            .is_some_and(|s| s.local_ipc.enabled);
        let local_ipc_endpoint = if meta.is_desktop_ipc {
            transport_snap
                .as_ref()
                .and_then(|s| s.local_ipc.bound_endpoint.clone())
        } else {
            None
        };
        let (ngc_peer_uds_enabled, ngc_peer_uds_ep_raw) = eng
            .as_ref()
            .map_or((false, None), |e| e.ngc_peer_uds_status());
        let ngc_peer_uds_endpoint = if meta.is_desktop_ipc {
            ngc_peer_uds_ep_raw
        } else {
            None
        };
        let offline_lan_enabled = transport_snap
            .as_ref()
            .is_some_and(|s| s.offline_lan.enabled);
        let offline_lan_endpoint = transport_snap
            .as_ref()
            .and_then(|s| s.offline_lan.bound_endpoint.clone());
        let (offline_lan_node_id, offline_lan_fingerprint, offline_lan_paired_peers) =
            match lan_summary {
                Some((node_id, fp, peers)) => (Some(node_id), Some(fp), peers),
                None => (
                    None,
                    None,
                    transport_snap.as_ref().map_or(0, |s| s.paired_peers),
                ),
            };
        json!({
            "inbound_enabled": inbound_enabled,
            "node_id": crate::gap_gateway::OMNI_NODE_ID,
            "max_hops": crate::gap_gateway::OMNI_MAX_HOPS,
            "http_path": NGC_HTTP_PATH,
            "grpc_path": NGC_GRPC_PATH,
            "peer_token_configured": peer_token_configured,
            "peer_token": peer_token,
            "local_ipc_enabled": local_ipc_enabled,
            "local_ipc_endpoint": local_ipc_endpoint,
            "ngc_peer_uds_enabled": ngc_peer_uds_enabled,
            "ngc_peer_uds_endpoint": ngc_peer_uds_endpoint,
            "offline_lan_enabled": offline_lan_enabled,
            "offline_lan_endpoint": offline_lan_endpoint,
            "offline_lan_node_id": offline_lan_node_id,
            "offline_lan_fingerprint": offline_lan_fingerprint,
            "offline_lan_paired_peers": offline_lan_paired_peers,
            "a2a_pqc_signed": true,
        })
    }
}

impl Connector for SystemConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("getAuthInfo", ProtoOpKind::Query, SideEffectHint::SeNone, "Return verified caller permission tier and guest flag from OMNI_CALLER_CTX.", vec![
                ex("Check current caller auth permission and guest status", "query { getAuthInfo { permission is_guest } }"),
                ex("Kiểm tra quyền xác thực hiện tại", "query { getAuthInfo { permission is_guest } }"),
                ex("查询当前调用者认证权限与访客状态", "query { getAuthInfo { permission is_guest } }"),
            ], "", false, vec![]),
            op_desc("getAgentSettings", ProtoOpKind::Query, SideEffectHint::SeNone, "Read persisted AI model, base URL, LAN/guest/federation flags, and System-1 toggle.", vec![
                ex("Read AI agent configuration settings", "query { getAgentSettings { agent_model api_base_url lan_access federation_inbound_enabled } }"),
                ex("Đọc cấu hình model AI và mạng LAN", "query { getAgentSettings { agent_model api_base_url lan_access use_system_one } }"),
                ex("获取AI代理模型与网络配置", "query { getAgentSettings { agent_model api_base_url use_system_one guest_access_enabled } }"),
            ], "", false, vec![]),
            op_desc("getServerInfo", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only HTTP server port, LAN IP, master/guest token, NGC endpoints, and web URL.", vec![
                ex("Get local server sharing info and master token", "query { getServerInfo { port url lan lanEnabled ngc_http_path federation_inbound_enabled } }"),
                ex("Xem thông tin cổng máy chủ Web UI và LAN", "query { getServerInfo { port url lanUrl guestLanUrl federation_inbound_enabled } }"),
                ex("获取桌面端本地HTTP服务器分享信息", "query { getServerInfo { port url lan ngc_http_path ngc_grpc_path } }"),
            ], "", false, vec![]),
            op_desc("listPairedDevicesCmd", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only list of paired companion devices.", vec![
                ex("List paired mobile and browser devices", "query { listPairedDevicesCmd { devices { id name permission_level created_at last_seen_at } } }"),
                ex("Liệt kê các thiết bị đã ghép đôi", "query { listPairedDevicesCmd { devices { id name permission_level } } }"),
                ex("列出已配对的手机与浏览器设备", "query { listPairedDevicesCmd { devices { id name permission_level } } }"),
            ], "", false, vec![]),
            op_desc("hasApiKey", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only check whether an LLM API key is stored in OS keychain.", vec![
                ex("Check if API key is configured in keychain", "query { hasApiKey }"),
                ex("Kiểm tra đã cấu hình API key trong Keychain chưa", "query { hasApiKey }"),
                ex("检查系统钥匙串中是否已保存API密钥", "query { hasApiKey }"),
            ], "", false, vec![]),
            op_desc("getSystemOneStatus", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only System-1 Laya router availability and health status.", vec![
                ex("Check System-1 local router status", "query { getSystemOneStatus { enabled reachable installed provider effective_provider model effective_model } }"),
                ex("Kiểm tra trạng thái bộ định tuyến System-1", "query { getSystemOneStatus { enabled reachable provider effective_model latency_ms } }"),
                ex("获取System-1本地决策路由器状态", "query { getSystemOneStatus { enabled reachable effective_provider effective_model } }"),
            ], "", false, vec![]),
            op_desc("getPendingDeepLink", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only consume pending omnimusic:// deep-link URI.", vec![
                ex("Read pending deep-link URI on launch", "query { getPendingDeepLink }"),
                ex("Đọc liên kết deep-link đang chờ xử lý", "query { getPendingDeepLink }"),
                ex("读取待处理的深层链接URI", "query { getPendingDeepLink }"),
            ], "", false, vec![]),
            op_desc("getFederationStatus", ProtoOpKind::Query, SideEffectHint::SeNone, "Read inbound GAP peer federation status, endpoint paths, hop limit, and desktop-only peer token.", vec![
                ex("Read inbound GAP peer federation status", "query { getFederationStatus { inbound_enabled node_id max_hops http_path grpc_path peer_token_configured peer_token } }"),
                ex("Kiểm tra trạng thái liên kết peer GAP", "query { getFederationStatus { inbound_enabled node_id max_hops peer_token_configured } }"),
                ex("查看GAP节点联邦入站状态与端点路径", "query { getFederationStatus { inbound_enabled node_id http_path grpc_path peer_token_configured } }"),
            ], "", false, vec![]),
            op_desc("setAgentSettings", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Update default AI model and OpenAI-compatible base URL.", vec![
                ex("Update AI agent model and API endpoint", "mutation { setAgentSettings(agentModel: \"gpt-5\", apiBaseUrl: \"https://api.openai.com/v1\") { agent_model api_base_url federation_inbound_enabled } }"),
                ex("Cập nhật tên model AI và đường dẫn API", "mutation { setAgentSettings(agentModel: \"llama3\") { agent_model api_base_url } }"),
                ex("修改默认AI模型与接口地址", "mutation { setAgentSettings(agentModel: \"gpt-5\") { agent_model api_base_url } }"),
            ], "", true, vec![]),
            op_desc("revokePairedDeviceCmd", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Revoke and delete a paired remote device token.", vec![
                ex("Revoke a paired device by ID", "mutation { revokePairedDeviceCmd(id: \"dev-1\") { ok id } }"),
                ex("Thu hồi quyền truy cập của thiết bị đã ghép đôi", "mutation { revokePairedDeviceCmd(id: \"dev-1\") { ok id } }"),
                ex("撤销已配对设备的访问权限", "mutation { revokePairedDeviceCmd(id: \"dev-1\") { ok id } }"),
            ], "", true, vec!["id"]),
            op_desc("openWebUi", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only open authenticated Web UI in default OS browser.", vec![
                ex("Open Omni Music Web UI in browser", "mutation { openWebUi }"),
                ex("Mở giao diện Web UI trên trình duyệt", "mutation { openWebUi }"),
                ex("在系统默认浏览器中打开Web控制界面", "mutation { openWebUi }"),
            ], "", true, vec![]),
            op_desc("setLanAccess", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only toggle LAN network visibility setting.", vec![
                ex("Enable LAN access for companion devices", "mutation { setLanAccess(enabled: true) }"),
                ex("Bật hoặc tắt quyền truy cập qua mạng LAN", "mutation { setLanAccess(enabled: true) }"),
                ex("开启或关闭局域网设备访问", "mutation { setLanAccess(enabled: true) }"),
            ], "", true, vec!["enabled"]),
            op_desc("setGuestAccess", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only toggle Cafe Guest QR token access.", vec![
                ex("Enable or disable Cafe guest token access", "mutation { setGuestAccess(enabled: true) }"),
                ex("Bật hoặc tắt chế độ khách mời quán cafe", "mutation { setGuestAccess(enabled: true) }"),
                ex("开启或关闭咖啡厅访客扫码点歌权限", "mutation { setGuestAccess(enabled: true) }"),
            ], "", true, vec!["enabled"]),
            op_desc("rotateGuestToken", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only rotate the Cafe Guest QR bearer token.", vec![
                ex("Generate a fresh guest QR token", "mutation { rotateGuestToken }"),
                ex("Tạo mới mã khách mời Cafe QR", "mutation { rotateGuestToken }"),
                ex("轮换并刷新访客二维码访问令牌", "mutation { rotateGuestToken }"),
            ], "", true, vec![]),
            op_desc("startPairingCmd", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only start SPAKE2-style 8-character device pairing session.", vec![
                ex("Start pairing code for a new remote device", "mutation { startPairingCmd(permissionLevel: \"playback\", deviceName: \"Phone\") { session_id code expires_in_seconds } }"),
                ex("Tạo mã ghép đôi cho thiết bị mới", "mutation { startPairingCmd(permissionLevel: \"read\") { session_id code expires_in_seconds } }"),
                ex("生成新设备配对码", "mutation { startPairingCmd(permissionLevel: \"playback\") { session_id code expires_in_seconds } }"),
            ], "", true, vec![]),
            op_desc("setApiKey", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only securely store API key in OS keychain.", vec![
                ex("Save API key into OS keychain", "mutation { setApiKey(key: \"sk-...\") { ok } }"),
                ex("Lưu API key vào Keychain hệ điều hành", "mutation { setApiKey(key: \"sk-...\") { ok } }"),
                ex("将API密钥安全存入系统钥匙串", "mutation { setApiKey(key: \"sk-...\") { ok } }"),
            ], "system.clearApiKey", true, vec![]),
            op_desc("clearApiKey", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Desktop-only remove stored LLM API key from OS keychain.", vec![
                ex("Clear stored API key from keychain", "mutation { clearApiKey { ok } }"),
                ex("Xoá API key đã lưu trong Keychain", "mutation { clearApiKey { ok } }"),
                ex("清除系统钥匙串中的API密钥", "mutation { clearApiKey { ok } }"),
            ], "", true, vec![]),
            op_desc("setSystemOneEnabled", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only enable or disable System-1 local router.", vec![
                ex("Toggle System-1 local model routing", "mutation { setSystemOneEnabled(enabled: true) }"),
                ex("Bật hoặc tắt System-1 định tuyến cục bộ", "mutation { setSystemOneEnabled(enabled: true) }"),
                ex("启用或禁用System-1本地决策路由", "mutation { setSystemOneEnabled(enabled: true) }"),
            ], "", true, vec!["enabled"]),
            op_desc("setMiniPlayer", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only toggle compact always-on-top mini player window.", vec![
                ex("Switch window to compact mini player", "mutation { setMiniPlayer(mini: true) { ok mini } }"),
                ex("Bật chế độ cửa sổ Mini Player", "mutation { setMiniPlayer(mini: true) { ok mini } }"),
                ex("切换桌面窗口为迷你播放器模式", "mutation { setMiniPlayer(mini: true) { ok mini } }"),
            ], "", true, vec![]),
            op_desc("updateOsMetadata", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only push current track metadata to OS Now Playing / MPRIS.", vec![
                ex("Update macOS Now Playing track info", "mutation { updateOsMetadata(title: \"Yellow\", artist: \"Coldplay\") { ok } }"),
                ex("Cập nhật thông tin bài hát lên trình điều khiển hệ điều hành", "mutation { updateOsMetadata(title: \"Yellow\", artist: \"Coldplay\") { ok } }"),
                ex("向操作系统媒体中心更新当前曲目信息", "mutation { updateOsMetadata(title: \"Yellow\", artist: \"Coldplay\") { ok } }"),
            ], "", true, vec!["title"]),
            op_desc("updateOsPlaybackState", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only sync playing/paused state with OS Now Playing controls.", vec![
                ex("Update OS Now Playing playing state", "mutation { updateOsPlaybackState(playing: true) { ok playing } }"),
                ex("Cập nhật trạng thái phát/dừng lên hệ điều hành", "mutation { updateOsPlaybackState(playing: true) { ok playing } }"),
                ex("同步播放暂停状态到系统媒体控制", "mutation { updateOsPlaybackState(playing: true) { ok playing } }"),
            ], "", true, vec![]),
            op_desc("installSiriShortcut", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only macOS Siri Shortcut installer.", vec![
                ex("Install Omni Music Siri Shortcut on macOS", "mutation { installSiriShortcut }"),
                ex("Cài đặt phím tắt Siri trên macOS", "mutation { installSiriShortcut }"),
                ex("安装macOS Siri捷径指令", "mutation { installSiriShortcut }"),
            ], "", true, vec![]),
            op_desc("setFederationInboundEnabled", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only enable or disable inbound GAP peer federation.", vec![
                ex("Enable inbound GAP peer federation", "mutation { setFederationInboundEnabled(enabled: true) { inbound_enabled node_id max_hops http_path grpc_path peer_token_configured peer_token } }"),
                ex("Bật hoặc tắt nhận yêu cầu liên kết peer GAP", "mutation { setFederationInboundEnabled(enabled: false) { inbound_enabled peer_token_configured } }"),
                ex("开启或关闭GAP节点联邦入站访问", "mutation { setFederationInboundEnabled(enabled: true) { inbound_enabled node_id peer_token_configured } }"),
            ], "", true, vec!["enabled"]),
            op_desc("rotateFederationPeerToken", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Desktop-only rotate the dedicated inbound GAP peer federation bearer token.", vec![
                ex("Rotate inbound GAP federation peer token", "mutation { rotateFederationPeerToken { inbound_enabled peer_token_configured peer_token } }"),
                ex("Tạo mới mã xác thực liên kết peer GAP", "mutation { rotateFederationPeerToken { peer_token_configured peer_token } }"),
                ex("轮换GAP联邦节点共享认证令牌", "mutation { rotateFederationPeerToken { peer_token_configured peer_token } }"),
            ], "", true, vec![]),
        ];

        describe_ok(
            "omni-music-system",
            Protocol::Custom,
            "system-v1",
            SDL,
            operations,
            vec![
                "AuthInfo",
                "AgentSettings",
                "PairedDevice",
                "ServerInfo",
                "SystemOneStatus",
                "PairingSessionInfo",
                "SystemAck",
                "FederationStatus",
            ],
            "Auth, server LAN/guest sharing, pairing, keychain, settings, System-1, federation & OS controls",
            false,
            false,
        )
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let op = strip_branch(&request.operation, "system");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;

        match op {
            "getAuthInfo" => {
                let info = json!({
                    "permission": meta.permission,
                    "is_guest": meta.is_guest,
                });
                ok_single_object_stream(Some(info))
            }
            "getAgentSettings" => {
                let mut settings = if let Some(ref app) = self.handles.app_handle {
                    crate::app_settings::load(app)
                } else {
                    crate::app_settings::load_in_dir(&self.handles.app_data_dir())
                };
                settings.federation_inbound_enabled = self.resolve_federation_inbound(&settings);
                settings.gap_response_cache_enabled = self
                    .handles
                    .gap_engine()
                    .map(|e| e.response_cache().is_enabled())
                    .unwrap_or_else(|| {
                        crate::app_settings::resolve_gap_response_cache_enabled(&settings)
                    });
                let val = serde_json::to_value(settings)
                    .map_err(|e| ngc_invalid(format!("serialize error: {e}")))?;
                ok_single_object_stream(Some(val))
            }
            "getServerInfo" => {
                Self::require_desktop(&meta, "getServerInfo")?;
                let handle = self
                    .handles
                    .server_handle_clone()
                    .ok_or_else(|| ngc_from_domain_err("Server not active".to_owned()))?;
                let dir = self.handles.app_data_dir();
                let want_lan = crate::app_settings::lan_access_in_dir(&dir);
                let guest_enabled = crate::app_settings::guest_access_enabled_in_dir(&dir);
                let mut info = crate::server::get_server_info_svc(want_lan, guest_enabled, &handle);
                let inbound_enabled = self.current_federation_inbound_enabled();
                if let Value::Object(ref mut map) = info {
                    map.insert(
                        "federation_inbound_enabled".to_owned(),
                        Value::Bool(inbound_enabled),
                    );
                    map.entry("ngc_http_path".to_owned())
                        .or_insert_with(|| Value::String(NGC_HTTP_PATH.to_owned()));
                    map.entry("ngc_grpc_path".to_owned())
                        .or_insert_with(|| Value::String(NGC_GRPC_PATH.to_owned()));
                }
                ok_single_object_stream(Some(info))
            }
            "listPairedDevicesCmd" => {
                Self::require_desktop(&meta, "listPairedDevicesCmd")?;
                let devices = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::db::list_paired_devices(conn).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                ok_single_object_stream(Some(json!({ "devices": devices })))
            }
            "hasApiKey" => {
                Self::require_desktop(&meta, "hasApiKey")?;
                ok_scalar_stream(Value::Bool(crate::secrets::has_api_key()))
            }
            "getSystemOneStatus" => {
                Self::require_desktop(&meta, "getSystemOneStatus")?;
                let probe = arg_bool(&args, &["probe"]).unwrap_or(false);
                let status = crate::app_settings::get_system_one_status_in_dir(
                    self.handles.app_data_dir(),
                    probe,
                )
                .await
                .map_err(ngc_from_domain_err)?;
                let val = serde_json::to_value(status)
                    .map_err(|e| ngc_invalid(format!("serialize error: {e}")))?;
                ok_single_object_stream(Some(val))
            }
            "getPendingDeepLink" => {
                Self::require_desktop(&meta, "getPendingDeepLink")?;
                let url = self
                    .handles
                    .with_pending_deep_link(|st| st.url.lock().ok().and_then(|mut g| g.take()));
                ok_scalar_stream(url.map(Value::String).unwrap_or(Value::Null))
            }
            "getFederationStatus" => {
                ok_single_object_stream(Some(self.federation_status_value(&meta)))
            }
            other => Err(ngc_invalid(format!("unknown system query `{other}`"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let op = strip_branch(&request.operation, "system");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;

        match op {
            "setAgentSettings" => {
                let agent_model = arg_str(&args, &["agentModel", "agent_model"]);
                let api_base_url = arg_str(&args, &["apiBaseUrl", "api_base_url"]);
                let fast_agent_model = arg_str(&args, &["fastAgentModel", "fast_agent_model"]);
                let gap_response_cache_enabled = arg_bool(
                    &args,
                    &["gapResponseCacheEnabled", "gap_response_cache_enabled"],
                );
                let gap_local_ipc_enabled =
                    arg_bool(&args, &["gapLocalIpcEnabled", "gap_local_ipc_enabled"]);
                let gap_offline_lan_pqc_enabled = arg_bool(
                    &args,
                    &["gapOfflineLanPqcEnabled", "gap_offline_lan_pqc_enabled"],
                );
                let gap_offline_lan_port_raw =
                    arg_i32(&args, &["gapOfflineLanPort", "gap_offline_lan_port"]);
                let youtube_browser_cookies =
                    arg_bool(&args, &["youtubeBrowserCookies", "youtube_browser_cookies"]);
                let touches_transport = gap_local_ipc_enabled.is_some()
                    || gap_offline_lan_pqc_enabled.is_some()
                    || gap_offline_lan_port_raw.is_some();
                if touches_transport || youtube_browser_cookies.is_some() {
                    Self::require_desktop(&meta, "setAgentSettings(transport)")?;
                }
                let gap_offline_lan_port = match gap_offline_lan_port_raw {
                    Some(p) => {
                        let http_port = crate::server::effective_port();
                        if !(1024..=65535).contains(&p) || (p as u16) == http_port {
                            return Err(ngc_invalid(format!(
                                "gapOfflineLanPort must be in 1024..=65535 and differ from HTTP port {http_port}"
                            )));
                        }
                        Some(p as u16)
                    }
                    None => None,
                };
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldUpdateAgentSettings": {
                            "agentModel": agent_model,
                            "apiBaseUrl": api_base_url,
                            "fastAgentModel": fast_agent_model,
                            "gapResponseCacheEnabled": gap_response_cache_enabled,
                            "gapLocalIpcEnabled": gap_local_ipc_enabled,
                            "gapOfflineLanPqcEnabled": gap_offline_lan_pqc_enabled,
                            "gapOfflineLanPort": gap_offline_lan_port,
                            "youtubeBrowserCookies": youtube_browser_cookies,
                        }
                    }));
                }
                let mut updated = if let Some(ref app) = self.handles.app_handle {
                    crate::app_settings::set_agent_settings(
                        app.clone(),
                        agent_model,
                        api_base_url,
                        fast_agent_model,
                        gap_response_cache_enabled,
                    )
                } else {
                    crate::app_settings::set_agent_settings_in_dir(
                        &self.handles.app_data_dir(),
                        agent_model,
                        api_base_url,
                        fast_agent_model,
                        gap_response_cache_enabled,
                    )
                }
                .map_err(ngc_from_domain_err)?;
                if touches_transport {
                    updated = crate::app_settings::set_gap_transport_settings_in_dir(
                        &self.handles.app_data_dir(),
                        self.handles.app_handle.as_ref(),
                        gap_local_ipc_enabled,
                        gap_offline_lan_pqc_enabled,
                        gap_offline_lan_port,
                    )
                    .map_err(ngc_from_domain_err)?;
                    if let Some(eng) = self.handles.gap_engine() {
                        if let Some(ipc_on) = gap_local_ipc_enabled {
                            if ipc_on {
                                eng.enable_default_local_ipc()
                                    .await
                                    .map_err(|e| ngc_from_domain_err(e.to_string()))?;
                                let _ = eng.enable_default_ngc_peer_uds().await;
                            } else {
                                eng.disable_local_ipc()
                                    .await
                                    .map_err(|e| ngc_from_domain_err(e.to_string()))?;
                                eng.disable_ngc_peer_uds().await;
                            }
                        }
                        if gap_offline_lan_pqc_enabled.is_some()
                            || (gap_offline_lan_port.is_some()
                                && updated.gap_offline_lan_pqc_enabled)
                        {
                            if updated.gap_offline_lan_pqc_enabled {
                                let http_port = crate::server::effective_port();
                                let lan_port = updated
                                    .gap_offline_lan_port
                                    .filter(|&p| p >= 1024 && p != http_port)
                                    .unwrap_or_else(|| http_port.saturating_add(1));
                                let san = crate::server::lan_ip();
                                eng.enable_offline_lan_pqc(
                                    format!("0.0.0.0:{lan_port}"),
                                    san.as_deref(),
                                )
                                .await
                                .map_err(|e| ngc_from_domain_err(e.to_string()))?;
                            } else {
                                eng.disable_offline_lan_pqc()
                                    .await
                                    .map_err(|e| ngc_from_domain_err(e.to_string()))?;
                            }
                        }
                    }
                }
                if let Some(yt_cookies) = youtube_browser_cookies {
                    updated = crate::app_settings::set_youtube_browser_cookies_in_dir(
                        &self.handles.app_data_dir(),
                        self.handles.app_handle.as_ref(),
                        yt_cookies,
                    )
                    .map_err(ngc_from_domain_err)?;
                    crate::streamer::set_youtube_browser_cookies_enabled(yt_cookies);
                }
                if let Some(cache_enabled) = gap_response_cache_enabled {
                    if let Some(eng) = self.handles.gap_engine() {
                        let cfg = if cache_enabled {
                            gap_transport::ResponseCacheConfig::enabled_default()
                        } else {
                            gap_transport::ResponseCacheConfig::default()
                        };
                        let _ = eng.set_response_cache_config(cfg);
                    }
                }
                updated.federation_inbound_enabled = self.resolve_federation_inbound(&updated);
                updated.gap_response_cache_enabled = self
                    .handles
                    .gap_engine()
                    .map(|e| e.response_cache().is_enabled())
                    .unwrap_or_else(|| {
                        crate::app_settings::resolve_gap_response_cache_enabled(&updated)
                    });
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "agent_settings" }),
                );
                mutate_ok(
                    serde_json::to_value(updated).map_err(|e| ngc_invalid(e.to_string()))?,
                    "",
                )
            }
            "revokePairedDeviceCmd" => {
                let id = req_str(&args, &["id"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldRevokePairedDevice": id }));
                }
                self.handles
                    .with_db_conn(|conn| {
                        crate::db::delete_paired_device(conn, &id).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "paired_devices" }),
                );
                mutate_ok(json!({ "ok": true, "id": id }), "")
            }
            "openWebUi" => {
                Self::require_desktop(&meta, "openWebUi")?;
                let target = arg_str(&args, &["target"]);
                if let Some(raw_target) = target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "web_ui")
                {
                    if request.dry_run {
                        return mutate_dry_run_ok(json!({ "wouldOpenDocTarget": raw_target }));
                    }
                    let url = crate::server::open_allowlisted_doc_url(raw_target)
                        .map_err(ngc_from_domain_err)?;
                    return mutate_ok(Value::String(url), "");
                }
                let handle = self
                    .handles
                    .server_handle_clone()
                    .ok_or_else(|| ngc_from_domain_err("Server not active".to_owned()))?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldOpen": format!("http://127.0.0.1:{}/", handle.port)
                    }));
                }
                let url = crate::server::open_web_ui_for_handle(&handle)
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::String(url), "")
            }
            "setLanAccess" => {
                Self::require_desktop(&meta, "setLanAccess")?;
                let enabled = req_bool(&args, &["enabled"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSetLanAccess": enabled }));
                }
                let out = if let Some(ref app) = self.handles.app_handle {
                    crate::app_settings::set_lan_access(app.clone(), enabled)
                } else {
                    crate::app_settings::set_lan_access_in_dir(&self.handles.app_data_dir(), enabled)
                }
                .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "server_access" }),
                );
                mutate_ok(Value::Bool(out), "")
            }
            "setGuestAccess" => {
                Self::require_desktop(&meta, "setGuestAccess")?;
                let enabled = req_bool(&args, &["enabled"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSetGuestAccess": enabled }));
                }
                let out = if let Some(ref app) = self.handles.app_handle {
                    crate::app_settings::set_guest_access(app.clone(), enabled)
                } else {
                    crate::app_settings::set_guest_access_in_dir(
                        &self.handles.app_data_dir(),
                        enabled,
                    )
                }
                .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "server_access" }),
                );
                mutate_ok(Value::Bool(out), "")
            }
            "rotateGuestToken" => {
                Self::require_desktop(&meta, "rotateGuestToken")?;
                let handle = self
                    .handles
                    .server_handle_clone()
                    .ok_or_else(|| ngc_from_domain_err("Server not active".to_owned()))?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldRotateGuestToken": true }));
                }
                let token =
                    crate::server::rotate_guest_token_in_dir(&self.handles.app_data_dir(), &handle)
                        .map_err(ngc_from_domain_err)?;
                self.register_gap_secret(&token);
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "server_access" }),
                );
                mutate_ok(Value::String(token), "")
            }
            "startPairingCmd" => {
                Self::require_desktop(&meta, "startPairingCmd")?;
                let permission_level = arg_str(&args, &["permissionLevel", "permission_level"])
                    .unwrap_or_else(|| "read".to_owned());
                let device_name = arg_str(&args, &["deviceName", "device_name"]);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldStartPairing": permission_level,
                        "deviceName": device_name
                    }));
                }
                let pairing = self.handles.pairing_state();
                let resp = crate::pairing::start_pairing(
                    &pairing,
                    crate::pairing::StartPairingRequest {
                        permission_level,
                        device_name,
                    },
                );
                mutate_ok(
                    serde_json::to_value(resp).map_err(|e| ngc_invalid(e.to_string()))?,
                    "",
                )
            }
            "setApiKey" => {
                Self::require_desktop(&meta, "setApiKey")?;
                let key = req_str(&args, &["key", "apiKey", "api_key"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSetApiKey": true }));
                }
                crate::secrets::set_api_key(key.clone()).map_err(ngc_from_domain_err)?;
                self.register_gap_secret(&key);
                self.handles
                    .emit_event("system-settings-changed", json!({ "section": "api_key" }));
                mutate_ok(json!({ "ok": true }), "")
            }
            "clearApiKey" => {
                Self::require_desktop(&meta, "clearApiKey")?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldClearApiKey": true }));
                }
                crate::secrets::clear_api_key().map_err(ngc_from_domain_err)?;
                self.handles
                    .emit_event("system-settings-changed", json!({ "section": "api_key" }));
                mutate_ok(json!({ "ok": true }), "")
            }
            "setSystemOneEnabled" => {
                Self::require_desktop(&meta, "setSystemOneEnabled")?;
                let enabled = req_bool(&args, &["enabled"])?;
                let provider = arg_str(&args, &["provider"]);
                let model = arg_str(&args, &["model"]);
                let system_one_url = arg_str(&args, &["systemOneUrl", "system_one_url"]);
                let api_key = arg_str(&args, &["apiKey", "api_key"]);
                let clear_api_key = arg_bool(&args, &["clearApiKey", "clear_api_key"]).unwrap_or(false);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSetSystemOneEnabled": enabled,
                        "provider": provider,
                        "model": model,
                        "systemOneUrl": system_one_url,
                        "clearApiKey": clear_api_key,
                    }));
                }
                let res = crate::app_settings::update_system_one_config_in_dir(
                    self.handles.app_data_dir(),
                    self.handles.app_handle.clone(),
                    self.handles.gap_engine(),
                    crate::app_settings::SystemOneConfigUpdate {
                        enabled,
                        provider,
                        model,
                        system_one_url,
                        api_key,
                        clear_api_key,
                    },
                )
                .await
                .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "system_one" }),
                );
                mutate_ok(Value::Bool(res.use_system_one), "")
            }
            "setMiniPlayer" => {
                Self::require_desktop(&meta, "setMiniPlayer")?;
                let mini = arg_bool(&args, &["mini", "enabled"]).unwrap_or(true);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSetMiniPlayer": mini }));
                }
                if let Some(ref app) = self.handles.app_handle {
                    crate::commands::window::set_mini_player_on_app(app, mini)
                        .map_err(ngc_from_domain_err)?;
                    self.handles.emit_event(
                        "agent-mini-player",
                        json!({ "enabled": mini, "already_applied": true }),
                    );
                } else {
                    self.handles
                        .emit_event("agent-mini-player", json!({ "enabled": mini }));
                }
                mutate_ok(json!({ "ok": true, "mini": mini }), "")
            }
            "updateOsMetadata" => {
                Self::require_desktop(&meta, "updateOsMetadata")?;
                let title = req_str(&args, &["title"])?;
                let artist = req_str(&args, &["artist"])?;
                let album = arg_str(&args, &["album"]).unwrap_or_default();
                let cover_url = arg_str(&args, &["coverUrl", "cover_url"]);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldUpdateOsMetadata": { "title": title, "artist": artist }
                    }));
                }
                self.handles
                    .with_os_controls(|st| {
                        crate::commands::window::update_os_metadata_with_state(
                            st,
                            &title,
                            &artist,
                            &album,
                            cover_url.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "ok": true }), "")
            }
            "updateOsPlaybackState" => {
                Self::require_desktop(&meta, "updateOsPlaybackState")?;
                let playing = arg_bool(&args, &["playing", "isPlaying", "is_playing"])
                    .ok_or_else(|| ngc_invalid("missing boolean argument: playing"))?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldUpdateOsPlaybackState": playing }));
                }
                self.handles
                    .with_os_controls(|st| {
                        crate::commands::window::update_os_playback_state_with_state(st, playing)
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "ok": true, "playing": playing }), "")
            }
            "installSiriShortcut" => {
                Self::require_desktop(&meta, "installSiriShortcut")?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldInstallSiriShortcut": true }));
                }
                let app = self.handles.app_handle.clone().ok_or_else(|| {
                    ngc_from_domain_err("installSiriShortcut requires desktop AppHandle".to_owned())
                })?;
                let out = crate::commands::siri::install_siri_shortcut(app)
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::String(out), "")
            }
            "setFederationInboundEnabled" => {
                Self::require_desktop(&meta, "setFederationInboundEnabled")?;
                let enabled = req_bool(&args, &["enabled"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSetFederationInboundEnabled": enabled }));
                }
                let dir = self.handles.app_data_dir();
                let updated =
                    crate::app_settings::set_federation_inbound_enabled_in_dir(&dir, enabled)
                        .map_err(ngc_from_domain_err)?;
                let effective = crate::app_settings::resolve_federation_inbound_enabled(&updated);
                if effective && self.current_federation_peer_token().is_none() {
                    let token =
                        crate::app_settings::load_or_create_federation_peer_token_in_dir(&dir)
                            .map_err(ngc_from_domain_err)?;
                    self.register_gap_secret(&token);
                    self.handles.set_federation_peer_token(Some(token));
                }
                self.handles.set_federation_inbound_enabled(effective);
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "federation" }),
                );
                mutate_ok(self.federation_status_value(&meta), "")
            }
            "rotateFederationPeerToken" => {
                Self::require_desktop(&meta, "rotateFederationPeerToken")?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldRotateFederationPeerToken": true }));
                }
                let dir = self.handles.app_data_dir();
                let token = crate::app_settings::rotate_federation_peer_token_in_dir(&dir)
                    .map_err(ngc_from_domain_err)?;
                self.register_gap_secret(&token);
                self.handles.set_federation_peer_token(Some(token));
                self.handles.emit_event(
                    "system-settings-changed",
                    json!({ "section": "federation" }),
                );
                mutate_ok(self.federation_status_value(&meta), "")
            }
            other => Err(ngc_invalid(format!("unknown system mutation `{other}`"))),
        }
    }
}
