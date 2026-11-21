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
    CallerMeta, OmniRuntimeHandles, arg_bool, arg_str, caller_meta_and_sanitize, describe_ok, ex,
    mutate_dry_run_ok, mutate_ok, ngc_forbidden, ngc_from_domain_err, ngc_invalid,
    ok_json_scalar_stream, ok_scalar_stream, op_desc, prost_struct_to_map, req_bool, req_str,
    strip_branch,
};

const SDL: &str = r#"
type Query {
    getAuthInfo: JSON!
    getAgentSettings: JSON!
    getServerInfo: JSON!
    listPairedDevicesCmd: JSON!
    hasApiKey: Boolean!
    getSystemOneStatus: JSON!
    getPendingDeepLink: String
}

type Mutation {
    setAgentSettings(
        agentModel: String,
        agent_model: String,
        apiBaseUrl: String,
        api_base_url: String
    ): JSON!

    revokePairedDeviceCmd(id: ID!): JSON!

    openWebUi: String!

    setLanAccess(enabled: Boolean!): Boolean!

    setGuestAccess(enabled: Boolean!): Boolean!

    rotateGuestToken: String!

    startPairingCmd(
        permissionLevel: String,
        permission_level: String,
        deviceName: String,
        device_name: String
    ): JSON!

    setApiKey(key: String, apiKey: String, api_key: String): JSON!

    clearApiKey: JSON!

    setSystemOneEnabled(enabled: Boolean!): Boolean!

    setMiniPlayer(mini: Boolean, enabled: Boolean): JSON!

    updateOsMetadata(
        title: String!,
        artist: String!,
        album: String,
        coverUrl: String,
        cover_url: String
    ): JSON!

    updateOsPlaybackState(playing: Boolean, isPlaying: Boolean, is_playing: Boolean): JSON!

    installSiriShortcut: String!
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
}

impl Connector for SystemConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("getAuthInfo", ProtoOpKind::Query, SideEffectHint::SeNone, "Return verified caller permission tier and guest flag from OMNI_CALLER_CTX.", vec![
                ex("Check current caller auth permission and guest status", "query { getAuthInfo }"),
                ex("Kiểm tra quyền xác thực hiện tại", "query { getAuthInfo }"),
                ex("查询当前调用者认证权限与访客状态", "query { getAuthInfo }"),
            ], "", false, vec![]),
            op_desc("getAgentSettings", ProtoOpKind::Query, SideEffectHint::SeNone, "Read persisted AI model, base URL, LAN/guest flags, and System-1 toggle.", vec![
                ex("Read AI agent configuration settings", "query { getAgentSettings }"),
                ex("Đọc cấu hình model AI và mạng LAN", "query { getAgentSettings }"),
                ex("获取AI代理模型与网络配置", "query { getAgentSettings }"),
            ], "", false, vec![]),
            op_desc("getServerInfo", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only HTTP server port, LAN IP, master/guest token, and web URL.", vec![
                ex("Get local server sharing info and master token", "query { getServerInfo }"),
                ex("Xem thông tin cổng máy chủ Web UI và LAN", "query { getServerInfo }"),
                ex("获取桌面端本地HTTP服务器分享信息", "query { getServerInfo }"),
            ], "", false, vec![]),
            op_desc("listPairedDevicesCmd", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only list of paired companion devices.", vec![
                ex("List paired mobile and browser devices", "query { listPairedDevicesCmd }"),
                ex("Liệt kê các thiết bị đã ghép đôi", "query { listPairedDevicesCmd }"),
                ex("列出已配对的手机与浏览器设备", "query { listPairedDevicesCmd }"),
            ], "", false, vec![]),
            op_desc("hasApiKey", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only check whether an LLM API key is stored in OS keychain.", vec![
                ex("Check if API key is configured in keychain", "query { hasApiKey }"),
                ex("Kiểm tra đã cấu hình API key trong Keychain chưa", "query { hasApiKey }"),
                ex("检查系统钥匙串中是否已保存API密钥", "query { hasApiKey }"),
            ], "", false, vec![]),
            op_desc("getSystemOneStatus", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only System-1 Laya router availability and health status.", vec![
                ex("Check System-1 local router status", "query { getSystemOneStatus }"),
                ex("Kiểm tra trạng thái bộ định tuyến System-1", "query { getSystemOneStatus }"),
                ex("获取System-1本地决策路由器状态", "query { getSystemOneStatus }"),
            ], "", false, vec![]),
            op_desc("getPendingDeepLink", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only consume pending omnimusic:// deep-link URI.", vec![
                ex("Read pending deep-link URI on launch", "query { getPendingDeepLink }"),
                ex("Đọc liên kết deep-link đang chờ xử lý", "query { getPendingDeepLink }"),
                ex("读取待处理的深层链接URI", "query { getPendingDeepLink }"),
            ], "", false, vec![]),
            op_desc("setAgentSettings", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Update default AI model and OpenAI-compatible base URL.", vec![
                ex("Update AI agent model and API endpoint", "mutation { setAgentSettings(agentModel: \"gpt-5\", apiBaseUrl: \"https://api.openai.com/v1\") }"),
                ex("Cập nhật tên model AI và đường dẫn API", "mutation { setAgentSettings(agentModel: \"llama3\") }"),
                ex("修改默认AI模型与接口地址", "mutation { setAgentSettings(agentModel: \"gpt-5\") }"),
            ], "", true, vec![]),
            op_desc("revokePairedDeviceCmd", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Revoke and delete a paired remote device token.", vec![
                ex("Revoke a paired device by ID", "mutation { revokePairedDeviceCmd(id: \"dev-1\") }"),
                ex("Thu hồi quyền truy cập của thiết bị đã ghép đôi", "mutation { revokePairedDeviceCmd(id: \"dev-1\") }"),
                ex("撤销已配对设备的访问权限", "mutation { revokePairedDeviceCmd(id: \"dev-1\") }"),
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
                ex("Start pairing code for a new remote device", "mutation { startPairingCmd(permissionLevel: \"playback\", deviceName: \"Phone\") }"),
                ex("Tạo mã ghép đôi cho thiết bị mới", "mutation { startPairingCmd(permissionLevel: \"read\") }"),
                ex("生成新设备配对码", "mutation { startPairingCmd(permissionLevel: \"playback\") }"),
            ], "", true, vec![]),
            op_desc("setApiKey", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only securely store API key in OS keychain.", vec![
                ex("Save API key into OS keychain", "mutation { setApiKey(key: \"sk-...\") }"),
                ex("Lưu API key vào Keychain hệ điều hành", "mutation { setApiKey(key: \"sk-...\") }"),
                ex("将API密钥安全存入系统钥匙串", "mutation { setApiKey(key: \"sk-...\") }"),
            ], "system.clearApiKey", true, vec![]),
            op_desc("clearApiKey", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Desktop-only remove stored LLM API key from OS keychain.", vec![
                ex("Clear stored API key from keychain", "mutation { clearApiKey }"),
                ex("Xoá API key đã lưu trong Keychain", "mutation { clearApiKey }"),
                ex("清除系统钥匙串中的API密钥", "mutation { clearApiKey }"),
            ], "", true, vec![]),
            op_desc("setSystemOneEnabled", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only enable or disable System-1 local router.", vec![
                ex("Toggle System-1 local model routing", "mutation { setSystemOneEnabled(enabled: true) }"),
                ex("Bật hoặc tắt System-1 định tuyến cục bộ", "mutation { setSystemOneEnabled(enabled: true) }"),
                ex("启用或禁用System-1本地决策路由", "mutation { setSystemOneEnabled(enabled: true) }"),
            ], "", true, vec!["enabled"]),
            op_desc("setMiniPlayer", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only toggle compact always-on-top mini player window.", vec![
                ex("Switch window to compact mini player", "mutation { setMiniPlayer(mini: true) }"),
                ex("Bật chế độ cửa sổ Mini Player", "mutation { setMiniPlayer(mini: true) }"),
                ex("切换桌面窗口为迷你播放器模式", "mutation { setMiniPlayer(mini: true) }"),
            ], "", true, vec![]),
            op_desc("updateOsMetadata", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only push current track metadata to OS Now Playing / MPRIS.", vec![
                ex("Update macOS Now Playing track info", "mutation { updateOsMetadata(title: \"Yellow\", artist: \"Coldplay\") }"),
                ex("Cập nhật thông tin bài hát lên trình điều khiển hệ điều hành", "mutation { updateOsMetadata(title: \"Yellow\", artist: \"Coldplay\") }"),
                ex("向操作系统媒体中心更新当前曲目信息", "mutation { updateOsMetadata(title: \"Yellow\", artist: \"Coldplay\") }"),
            ], "", true, vec!["title"]),
            op_desc("updateOsPlaybackState", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only sync playing/paused state with OS Now Playing controls.", vec![
                ex("Update OS Now Playing playing state", "mutation { updateOsPlaybackState(playing: true) }"),
                ex("Cập nhật trạng thái phát/dừng lên hệ điều hành", "mutation { updateOsPlaybackState(playing: true) }"),
                ex("同步播放暂停状态到系统媒体控制", "mutation { updateOsPlaybackState(playing: true) }"),
            ], "", true, vec![]),
            op_desc("installSiriShortcut", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only macOS Siri Shortcut installer.", vec![
                ex("Install Omni Music Siri Shortcut on macOS", "mutation { installSiriShortcut }"),
                ex("Cài đặt phím tắt Siri trên macOS", "mutation { installSiriShortcut }"),
                ex("安装macOS Siri捷径指令", "mutation { installSiriShortcut }"),
            ], "", true, vec![]),
        ];

        describe_ok(
            "omni-music-system",
            Protocol::Custom,
            "system-v1",
            SDL,
            operations,
            vec!["AgentSettings", "PairedDevice", "ServerInfo"],
            "Auth, server LAN/guest sharing, pairing, keychain, settings, System-1 & OS controls",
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
                ok_json_scalar_stream("getAuthInfo", info)
            }
            "getAgentSettings" => {
                let settings = if let Some(ref app) = self.handles.app_handle {
                    crate::app_settings::load(app)
                } else {
                    crate::app_settings::load_in_dir(&self.handles.app_data_dir())
                };
                let val = serde_json::to_value(settings)
                    .map_err(|e| ngc_invalid(format!("serialize error: {e}")))?;
                ok_json_scalar_stream("getAgentSettings", val)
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
                let info = crate::server::get_server_info_svc(want_lan, guest_enabled, &handle);
                ok_json_scalar_stream("getServerInfo", info)
            }
            "listPairedDevicesCmd" => {
                Self::require_desktop(&meta, "listPairedDevicesCmd")?;
                let devices = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::db::list_paired_devices(conn).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                ok_json_scalar_stream("listPairedDevicesCmd", json!({ "devices": devices }))
            }
            "hasApiKey" => {
                Self::require_desktop(&meta, "hasApiKey")?;
                ok_scalar_stream(Value::Bool(crate::secrets::has_api_key()))
            }
            "getSystemOneStatus" => {
                Self::require_desktop(&meta, "getSystemOneStatus")?;
                let status = crate::app_settings::get_system_one_status_in_dir(
                    self.handles.app_data_dir(),
                )
                .await
                .map_err(ngc_from_domain_err)?;
                let val = serde_json::to_value(status)
                    .map_err(|e| ngc_invalid(format!("serialize error: {e}")))?;
                ok_json_scalar_stream("getSystemOneStatus", val)
            }
            "getPendingDeepLink" => {
                Self::require_desktop(&meta, "getPendingDeepLink")?;
                let url = self
                    .handles
                    .with_pending_deep_link(|st| st.url.lock().ok().and_then(|mut g| g.take()));
                ok_scalar_stream(url.map(Value::String).unwrap_or(Value::Null))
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
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldUpdateAgentSettings": {
                            "agentModel": agent_model,
                            "apiBaseUrl": api_base_url
                        }
                    }));
                }
                let updated = if let Some(ref app) = self.handles.app_handle {
                    crate::app_settings::set_agent_settings(
                        app.clone(),
                        agent_model,
                        api_base_url,
                    )
                } else {
                    crate::app_settings::set_agent_settings_in_dir(
                        &self.handles.app_data_dir(),
                        agent_model,
                        api_base_url,
                    )
                }
                .map_err(ngc_from_domain_err)?;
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
                mutate_ok(json!({ "ok": true, "id": id }), "")
            }
            "openWebUi" => {
                Self::require_desktop(&meta, "openWebUi")?;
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
                crate::secrets::set_api_key(key).map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "ok": true }), "")
            }
            "clearApiKey" => {
                Self::require_desktop(&meta, "clearApiKey")?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldClearApiKey": true }));
                }
                crate::secrets::clear_api_key().map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "ok": true }), "")
            }
            "setSystemOneEnabled" => {
                Self::require_desktop(&meta, "setSystemOneEnabled")?;
                let enabled = req_bool(&args, &["enabled"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSetSystemOneEnabled": enabled }));
                }
                let res = crate::app_settings::set_system_one_enabled_in_dir(
                    self.handles.app_data_dir(),
                    enabled,
                    None,
                )
                .await
                .map_err(ngc_from_domain_err)?;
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
            other => Err(ngc_invalid(format!("unknown system mutation `{other}`"))),
        }
    }
}
