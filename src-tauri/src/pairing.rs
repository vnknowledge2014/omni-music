//! Ephemeral PAKE-style pairing for remote CLI agents.
//!
//! A remote agent (OmniMusicCLI) pairs with the desktop app over the LAN by
//! reading a short code displayed in the app. The code is used to derive a
//! transient session key via HKDF; the CLI proves possession of the key with an
//! HMAC, and the app responds with a long-lived bearer token encrypted under
//! that session key. The token is then stored in the OS keychain on the remote
//! machine.
//!
//! Design goals:
//! - No copy-paste of long tokens.
//! - Token never transits unencrypted during pairing.
//! - MITM during pairing cannot derive the session key without the short code.
//! - Pairing sessions are single-use and expire after a few minutes.

use aes_gcm::{
    aead::{Aead, AeadCore, OsRng},
    Aes256Gcm, Key, KeyInit,
};
use base32::{encode as base32_encode, Alphabet as Base32Alphabet};
use base64::Engine as _;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub const MAX_PENDING_SESSIONS: usize = 3;
pub const MAX_FAILED_ATTEMPTS: u32 = 5;

/// Domain label for pairing key derivation.
const PAIR_DOMAIN_V2: &[u8] = b"omnimusic-pair-v2";
const PROOF_CLIENT_LABEL: &[u8] = b"client";
const PROOF_SERVER_LABEL: &[u8] = b"server";
const TOKEN_WRAP_LABEL: &[u8] = b"token-wrap";

/// Lifetime of a pairing session before it is garbage-collected.
const PAIRING_TTL: Duration = Duration::from_secs(5 * 60);

/// Length of the human-readable pairing code.
const CODE_LENGTH: usize = 8;

type HmacSha256 = Hmac<Sha256>;

pub struct IpRateLimiter {
    attempts: HashMap<IpAddr, Vec<Instant>>,
    window: Duration,
    max_attempts: usize,
}

impl IpRateLimiter {
    pub fn new(max_attempts: usize, window: Duration) -> Self {
        Self {
            attempts: HashMap::new(),
            window,
            max_attempts,
        }
    }

    pub fn check_and_record(&mut self, ip: IpAddr) -> Result<(), Duration> {
        let now = Instant::now();
        let entry = self.attempts.entry(ip).or_default();
        entry.retain(|&t| now.duration_since(t) < self.window);
        if entry.len() >= self.max_attempts {
            let oldest = entry[0];
            let elapsed = now.duration_since(oldest);
            let retry_after = self.window.saturating_sub(elapsed);
            return Err(retry_after.max(Duration::from_secs(1)));
        }
        entry.push(now);
        Ok(())
    }

    /// Return `Some(retry_after)` if `ip` has already reached `max_attempts` in the active window, without recording a new failure.
    pub fn is_rate_limited(&mut self, ip: IpAddr) -> Option<Duration> {
        let now = Instant::now();
        let entry = self.attempts.get_mut(&ip)?;
        entry.retain(|&t| now.duration_since(t) < self.window);
        if entry.len() >= self.max_attempts {
            let elapsed = now.duration_since(entry[0]);
            Some(self.window.saturating_sub(elapsed).max(Duration::from_secs(1)))
        } else {
            None
        }
    }

    pub fn sweep(&mut self) {
        let now = Instant::now();
        let window = self.window;
        self.attempts.retain(|_, timestamps| {
            timestamps.retain(|&t| now.duration_since(t) < window);
            !timestamps.is_empty()
        });
    }

    pub fn len(&self) -> usize {
        self.attempts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.attempts.is_empty()
    }
}

/// Mutable pairing state kept in Tauri state.
#[derive(Clone)]
pub struct PairingState {
    inner: Arc<Mutex<PairingSessions>>,
}

impl Default for PairingState {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(PairingSessions::new())),
        }
    }

    pub fn with_sessions<F, T>(&self, f: F) -> T
    where
        F: FnOnce(&mut PairingSessions) -> T,
    {
        let mut sessions = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut sessions)
    }

    pub fn check_rate_limit(&self, ip: IpAddr) -> Result<(), Duration> {
        self.with_sessions(|sessions| sessions.rate_limiter.check_and_record(ip))
    }
}

/// In-memory store of pending pairing sessions.
pub struct PairingSessions {
    pub sessions: HashMap<String, PairingSession>,
    pub rate_limiter: IpRateLimiter,
}

impl Default for PairingSessions {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingSessions {
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            rate_limiter: IpRateLimiter::new(10, Duration::from_secs(60)),
        }
    }

    pub fn sweep(&mut self) {
        let now = Instant::now();
        self.sessions
            .retain(|_, session| now.duration_since(session.created_at) < PAIRING_TTL);
        self.rate_limiter.sweep();
    }

    pub fn insert(&mut self, session: PairingSession) {
        self.sweep();
        while self.sessions.len() >= MAX_PENDING_SESSIONS {
            if let Some(oldest_id) = self
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.created_at)
                .map(|(id, _)| id.clone())
            {
                self.sessions.remove(&oldest_id);
            } else {
                break;
            }
        }
        self.sessions.insert(session.id.clone(), session);
    }

    pub fn remove(&mut self, id: &str) -> Option<PairingSession> {
        self.sweep();
        self.sessions.remove(id)
    }

    /// Record a failed pairing proof across all active pending sessions (`1..=3`).
    ///
    /// Increments `failed_attempts` on every pending session, immediately evicts any
    /// session whose `failed_attempts >= MAX_FAILED_ATTEMPTS`, and returns `true` if
    /// at least one session reached `MAX_FAILED_ATTEMPTS` and was destroyed.
    pub fn record_failed_attempt(&mut self) -> bool {
        let mut is_locked = false;
        self.sessions.retain(|_, session| {
            session.failed_attempts += 1;
            if session.failed_attempts >= MAX_FAILED_ATTEMPTS {
                is_locked = true;
                false
            } else {
                true
            }
        });
        is_locked
    }
}

/// A pending pairing session.
pub struct PairingSession {
    pub id: String,
    pub code: String,
    pub created_at: Instant,
    pub failed_attempts: u32,
    /// Once the CLI has proved possession of the code, the app fills this and
    /// signals completion via the WebSocket channel.
    pub result: Option<PairingResult>,
}

#[derive(Clone)]
pub struct PairingResult {
    pub token: String,
    pub device_id: String,
    pub device_name: String,
    pub permission_level: String,
}

/// Request body for `POST /api/pairing/start`.
#[derive(Deserialize)]
pub struct StartPairingRequest {
    #[serde(default = "default_permission")]
    pub permission_level: String,
    #[serde(default)]
    pub device_name: Option<String>,
}

fn default_permission() -> String {
    "read".to_string()
}

/// Response from `POST /api/pairing/start`.
#[derive(Serialize)]
pub struct StartPairingResponse {
    pub session_id: String,
    pub code: String,
    pub expires_in_seconds: u64,
}

/// WebSocket protocol messages.
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum PairingMessage {
    #[serde(rename = "hello")]
    Hello { client_nonce: String },
    #[serde(rename = "challenge")]
    Challenge { server_nonce: String },
    #[serde(rename = "proof")]
    Proof { client_proof: String },
    #[serde(rename = "wrapped_token")]
    WrappedToken {
        server_proof: String,
        ciphertext: String,
        nonce: String,
        device_id: String,
        permission_level: String,
    },
    #[serde(rename = "error")]
    Error {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        locked: Option<bool>,
    },
}

/// Generate a random 8-character base32 code.
pub fn generate_pairing_code() -> String {
    let bytes: Vec<u8> = (0..5).map(|_| rand::random::<u8>()).collect();
    let encoded = base32_encode(Base32Alphabet::Crockford, &bytes);
    encoded[..CODE_LENGTH.min(encoded.len())].to_uppercase()
}

/// Hash a bearer token for storage in the database.
pub fn hash_token(token: &str) -> String {
    use sha2::Digest;
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    to_hex(&hasher.finalize())
}

/// Derive the transient session key from code and nonces.
pub fn derive_session_key(
    code: &str,
    client_nonce: &str,
    server_nonce: &str,
) -> [u8; 32] {
    let clean_code = code.replace('-', "").trim().to_uppercase();
    let info = format!("omnimusic-pair-v2|{}|{}", client_nonce, server_nonce);
    let hkdf = Hkdf::<Sha256>::new(Some(PAIR_DOMAIN_V2), clean_code.as_bytes());
    let mut okm = [0u8; 32];
    hkdf.expand(info.as_bytes(), &mut okm)
        .expect("32-byte output is valid for HKDF-SHA256");
    okm
}

/// Derive the wrapping key used to encrypt the bearer token.
pub fn derive_token_wrap_key(session_key: &[u8; 32]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(TOKEN_WRAP_LABEL), session_key);
    let mut okm = [0u8; 32];
    hkdf.expand(b"", &mut okm)
        .expect("32-byte output is valid for HKDF-SHA256");
    okm
}

/// Compute the client proof the app expects.
pub fn client_proof(session_key: &[u8; 32]) -> String {
    let mut mac =
        <HmacSha256 as hmac::Mac>::new_from_slice(session_key).expect("HMAC accepts any key size");
    mac.update(PROOF_CLIENT_LABEL);
    to_hex(&mac.finalize().into_bytes())
}

/// Compute the server proof verifying the server to the client.
pub fn server_proof(session_key: &[u8; 32]) -> String {
    let mut mac =
        <HmacSha256 as hmac::Mac>::new_from_slice(session_key).expect("HMAC accepts any key size");
    mac.update(PROOF_SERVER_LABEL);
    to_hex(&mac.finalize().into_bytes())
}

/// Verify a client proof.
pub fn verify_client_proof(session_key: &[u8; 32], proof_hex: &str) -> bool {
    let expected = client_proof(session_key);
    constant_time_eq(&expected, proof_hex)
}

/// Encrypt a bearer token under the session-derived wrapping key.
pub fn wrap_token(session_key: &[u8; 32], token: &str) -> (Vec<u8>, Vec<u8>) {
    let wrap_key = derive_token_wrap_key(session_key);
    let key = Key::<Aes256Gcm>::from_slice(&wrap_key);
    let cipher = Aes256Gcm::new(key);
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(&nonce, token.as_bytes())
        .expect("AES-GCM encryption should not fail");
    (ciphertext, nonce.to_vec())
}

/// Decrypt a bearer token under the session-derived wrapping key.
pub fn unwrap_token(
    session_key: &[u8; 32],
    ciphertext: &[u8],
    nonce: &[u8],
) -> Result<String, String> {
    let wrap_key = derive_token_wrap_key(session_key);
    let key = Key::<Aes256Gcm>::from_slice(&wrap_key);
    let cipher = Aes256Gcm::new(key);
    let nonce = aes_gcm::Nonce::from_slice(nonce);
    let plaintext = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| "Token decryption failed: invalid code or tampered payload".to_string())?;
    String::from_utf8(plaintext).map_err(|_| "Token is not valid UTF-8".to_string())
}

/// Start a new pairing session and return the code to display.
/// Start a new pairing session and return the code to display.
pub fn start_pairing(state: &PairingState, req: StartPairingRequest) -> StartPairingResponse {
    let session_id = uuid::Uuid::new_v4().to_string();
    let code = generate_pairing_code();
    let permission_level = match req.permission_level.as_str() {
        "playback" => "playback",
        "write" => "write",
        _ => "read",
    };
    let device_name = req
        .device_name
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Remote Agent".to_string());

    let session = PairingSession {
        id: session_id.clone(),
        code: code.clone(),
        created_at: Instant::now(),
        failed_attempts: 0,
        result: Some(PairingResult {
            token: uuid::Uuid::new_v4().to_string(),
            device_id: uuid::Uuid::new_v4().to_string(),
            device_name,
            permission_level: permission_level.to_string(),
        }),
    };

    state.with_sessions(|sessions| sessions.insert(session));

    StartPairingResponse {
        session_id,
        code,
        expires_in_seconds: PAIRING_TTL.as_secs(),
    }
}

/// Issue a paired-device token for a successfully verified session.
fn issue_device_token(app: &AppHandle, session: &PairingResult) -> Result<(), String> {
    let db_state = app
        .try_state::<crate::db::DbState>()
        .ok_or("Database not ready")?;
    let conn = db_state.conn.lock().map_err(|e| e.to_string())?;
    let token_hash = hash_token(&session.token);
    crate::db::add_paired_device(
        &conn,
        &session.device_id,
        &session.device_name,
        &token_hash,
        &session.permission_level,
    )
    .map_err(|e| format!("Failed to store paired device: {}", e))?;
    Ok(())
}

/// WebSocket handler for a pairing session.
///
/// This is invoked from the axum route /api/pairing/ws. It owns the axum WebSocket stream.
pub async fn handle_pairing_socket(
    app: AppHandle,
    state: PairingState,
    mut ws: axum::extract::ws::WebSocket,
) {
    // Read the first hello message.
    let hello = match ws.recv().await {
        Some(Ok(axum::extract::ws::Message::Text(text))) => text.as_str().to_string(),
        Some(Ok(axum::extract::ws::Message::Binary(bin))) => {
            String::from_utf8_lossy(&bin).to_string()
        }
        _ => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Expected hello message",
                    None,
                )))
                .await;
            return;
        }
    };

    let client_nonce = match serde_json::from_str::<PairingMessage>(&hello) {
        Ok(PairingMessage::Hello { client_nonce }) => client_nonce,
        _ => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Invalid hello message",
                    None,
                )))
                .await;
            return;
        }
    };

    let server_nonce = uuid::Uuid::new_v4().to_string();

    // Respond with challenge.
    let challenge = PairingMessage::Challenge {
        server_nonce: server_nonce.clone(),
    };
    let _ = ws
        .send(axum::extract::ws::Message::Binary(
            serde_json::to_vec(&challenge).unwrap().into(),
        ))
        .await;

    // Read proof.
    let proof_msg = match ws.recv().await {
        Some(Ok(axum::extract::ws::Message::Text(text))) => text.as_str().to_string(),
        Some(Ok(axum::extract::ws::Message::Binary(bin))) => {
            String::from_utf8_lossy(&bin).to_string()
        }
        _ => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Expected proof message",
                    None,
                )))
                .await;
            return;
        }
    };

    let proof = match serde_json::from_str::<PairingMessage>(&proof_msg) {
        Ok(PairingMessage::Proof { client_proof }) => client_proof,
        _ => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Invalid proof message",
                    None,
                )))
                .await;
            return;
        }
    };

    // Constant-time proof evaluation across pending sessions
    struct Candidate {
        id: String,
        code: String,
        is_dummy: bool,
    }

    let (match_result, is_locked) = {
        let mut sessions = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        sessions.sweep();

        let mut candidates: Vec<Candidate> = sessions
            .sessions
            .values()
            .map(|s| Candidate {
                id: s.id.clone(),
                code: s.code.clone(),
                is_dummy: false,
            })
            .collect();

        // Pad candidates up to MAX_PENDING_SESSIONS (3) with dummy entries to guarantee constant time
        while candidates.len() < MAX_PENDING_SESSIONS {
            candidates.push(Candidate {
                id: "__dummy__".to_string(),
                code: "00000000".to_string(),
                is_dummy: true,
            });
        }

        let mut matched_id: Option<String> = None;
        let mut matched_key: Option<[u8; 32]> = None;

        for cand in &candidates {
            let cand_key = derive_session_key(&cand.code, &client_nonce, &server_nonce);
            let expected_proof = client_proof(&cand_key);
            let is_match = constant_time_eq(&expected_proof, &proof);
            if is_match && !cand.is_dummy && matched_id.is_none() {
                matched_id = Some(cand.id.clone());
                matched_key = Some(cand_key);
            }
        }

        if let (Some(id), Some(key)) = (matched_id, matched_key) {
            let session = sessions.sessions.remove(&id);
            (session.and_then(|s| s.result).map(|r| (r, key)), false)
        } else {
            let is_locked = sessions.record_failed_attempt();
            (None, is_locked)
        }
    };

    match match_result {
        Some((pairing_result, session_key)) => {
            if let Err(e) = issue_device_token(&app, &pairing_result) {
                let _ = ws
                    .send(axum::extract::ws::Message::Binary(error_bytes(&e, None)))
                    .await;
                return;
            }
            let s_proof = server_proof(&session_key);
            let (ciphertext, nonce) = wrap_token(&session_key, &pairing_result.token);
            let response = PairingMessage::WrappedToken {
                server_proof: s_proof,
                ciphertext: base64_encode(&ciphertext),
                nonce: base64_encode(&nonce),
                device_id: pairing_result.device_id.clone(),
                permission_level: pairing_result.permission_level.clone(),
            };
            let _ = ws
                .send(axum::extract::ws::Message::Binary(
                    serde_json::to_vec(&response).unwrap().into(),
                ))
                .await;

            // Give the peer a moment to read the message before closing.
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        None => {
            let msg = if is_locked {
                "Pairing session locked and destroyed after 5 failed attempts"
            } else {
                "Invalid pairing code or expired session"
            };
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    msg,
                    if is_locked { Some(true) } else { None },
                )))
                .await;
        }
    }
}

fn error_bytes(message: &str, locked: Option<bool>) -> axum::body::Bytes {
    serde_json::to_vec(&PairingMessage::Error {
        message: message.to_string(),
        locked,
    })
    .unwrap()
    .into()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn base64_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Check whether `dev_id` is a PAKE-paired device stored in `paired_devices`
/// using the non-blocking SQLite WAL reader pool.
pub fn is_paired_device_id_in_conn(conn: &rusqlite::Connection, dev_id: &str) -> bool {
    let trimmed = dev_id.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("desktop") {
        return false;
    }
    conn.query_row(
        "SELECT 1 FROM paired_devices WHERE id = ?1 LIMIT 1",
        rusqlite::params![trimmed],
        |_| Ok(1i32),
    )
    .is_ok()
}

/// Fast check whether `dev_id` belongs to a PAKE-paired remote CLI/MCP device.
pub fn is_paired_device_id(app: &AppHandle, dev_id: &str) -> bool {
    let trimmed = dev_id.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("desktop") {
        return false;
    }
    let Some(db_state) = app.try_state::<crate::db::DbState>() else {
        return false;
    };
    let Ok(conn) = db_state.reader() else {
        return false;
    };
    is_paired_device_id_in_conn(&conn, trimmed)
}

fn should_touch_device_last_seen(dev_id: &str) -> bool {
    static LAST_TOUCH: std::sync::OnceLock<Mutex<HashMap<String, Instant>>> =
        std::sync::OnceLock::new();
    let map_lock = LAST_TOUCH.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map_lock.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let throttle = Duration::from_secs(60);
    if map.len() > 512 {
        map.retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(300));
    }
    if let Some(&prev) = map.get(dev_id) {
        if now.duration_since(prev) < throttle {
            return false;
        }
    }
    map.insert(dev_id.to_string(), now);
    true
}

/// Look up a device token hash and return its permission level if valid.
pub fn verify_device_token(app: &AppHandle, token: &str) -> Option<(String, String)> {
    let db_state = app.try_state::<crate::db::DbState>()?;
    let hash = hash_token(token);
    let device = {
        let reader = db_state.reader().ok()?;
        crate::db::get_paired_device_by_token_hash(&reader, &hash).ok()??
    };
    if should_touch_device_last_seen(&device.id) {
        if let Ok(writer) = db_state.conn.try_lock() {
            let _ = crate::db::touch_paired_device(&writer, &device.id);
        }
    }
    Some((device.id, device.permission_level))
}

/// Look up a paired device token via [`crate::connectors::OmniRuntimeHandles`] (desktop or headless).
pub fn verify_device_token_with_handles(
    handles: &crate::connectors::OmniRuntimeHandles,
    token: &str,
) -> Option<(String, String)> {
    if let Some(ref app) = handles.app_handle {
        return verify_device_token(app, token);
    }
    let hash = hash_token(token);
    let device = handles
        .with_db_reader(|reader| {
            crate::db::get_paired_device_by_token_hash(reader, &hash).map_err(|e| e.to_string())
        })
        .ok()??;
    if should_touch_device_last_seen(&device.id) {
        let _ = handles.with_db_conn(|writer| {
            let _ = crate::db::touch_paired_device(writer, &device.id);
            Ok(())
        });
    }
    Some((device.id, device.permission_level))
}

/// Start a pairing session from the settings UI.
#[tauri::command]
pub fn start_pairing_cmd(
    state: tauri::State<'_, PairingState>,
    permission_level: Option<String>,
    device_name: Option<String>,
) -> Result<StartPairingResponse, String> {
    let req = StartPairingRequest {
        permission_level: permission_level.unwrap_or_else(|| "read".to_string()),
        device_name,
    };
    Ok(start_pairing(&state, req))
}

/// List paired devices for the settings UI.
#[tauri::command]
pub fn list_paired_devices_cmd(app: AppHandle) -> Result<Value, String> {
    let db_state = app
        .try_state::<crate::db::DbState>()
        .ok_or("Database not ready")?;
    let conn = db_state.conn.lock().map_err(|e| e.to_string())?;
    let devices = crate::db::list_paired_devices(&conn).map_err(|e| e.to_string())?;
    Ok(json!({ "devices": devices }))
}

/// Revoke a paired device.
#[tauri::command]
pub fn revoke_paired_device_cmd(app: AppHandle, id: String) -> Result<(), String> {
    let db_state = app
        .try_state::<crate::db::DbState>()
        .ok_or("Database not ready")?;
    let conn = db_state.conn.lock().map_err(|e| e.to_string())?;
    crate::db::delete_paired_device(&conn, &id).map_err(|e| e.to_string())
}

/// Constant-time equality helper used by this module.
fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes()
        .zip(b.bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_8_chars() {
        let code = generate_pairing_code();
        assert_eq!(code.len(), CODE_LENGTH);
        assert!(code.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn derive_session_key_is_deterministic() {
        let k1 = derive_session_key("ABCD-1234", "nonce-a", "nonce-b");
        let k2 = derive_session_key("ABCD-1234", "nonce-a", "nonce-b");
        assert_eq!(k1, k2);
    }

    #[test]
    fn wrap_and_unwrap_roundtrip() {
        let key = derive_session_key("ABCD-1234", "nonce-a", "nonce-b");
        let (ct, nonce) = wrap_token(&key, "my-secret-token");
        let pt = unwrap_token(&key, &ct, &nonce).unwrap();
        assert_eq!(pt, "my-secret-token");
    }

    #[test]
    fn wrong_code_fails_unwrap() {
        let key = derive_session_key("ABCD-1234", "nonce-a", "nonce-b");
        let wrong_key = derive_session_key("WXYZ-9876", "nonce-a", "nonce-b");
        let (ct, nonce) = wrap_token(&key, "my-secret-token");
        assert!(unwrap_token(&wrong_key, &ct, &nonce).is_err());
    }

    #[test]
    fn mutual_auth_proofs() {
        let key = derive_session_key("ABCD-1234", "nonce-a", "nonce-b");
        let c_proof = client_proof(&key);
        let s_proof = server_proof(&key);
        assert_ne!(c_proof, s_proof);
        assert!(verify_client_proof(&key, &c_proof));
        assert!(!verify_client_proof(&key, &s_proof));
    }

    #[test]
    fn max_pending_sessions_cap_and_eviction() {
        let state = PairingState::new();
        let r1 = start_pairing(&state, StartPairingRequest { permission_level: "read".into(), device_name: None });
        let r2 = start_pairing(&state, StartPairingRequest { permission_level: "read".into(), device_name: None });
        let r3 = start_pairing(&state, StartPairingRequest { permission_level: "read".into(), device_name: None });
        assert_eq!(state.with_sessions(|s| s.sessions.len()), 3);

        // Fourth session evicts the oldest (r1)
        let r4 = start_pairing(&state, StartPairingRequest { permission_level: "read".into(), device_name: None });
        assert_eq!(state.with_sessions(|s| s.sessions.len()), 3);
        assert!(state.with_sessions(|s| !s.sessions.contains_key(&r1.session_id)));
        assert!(state.with_sessions(|s| s.sessions.contains_key(&r2.session_id)));
        assert!(state.with_sessions(|s| s.sessions.contains_key(&r3.session_id)));
        assert!(state.with_sessions(|s| s.sessions.contains_key(&r4.session_id)));
    }

    #[test]
    fn proof_message_never_serializes_code_field() {
        let msg = PairingMessage::Proof {
            client_proof: "0123456789abcdef".to_string(),
        };
        let serialized = serde_json::to_string(&msg).unwrap();
        assert_eq!(
            serialized,
            r#"{"type":"proof","client_proof":"0123456789abcdef"}"#
        );
        assert!(!serialized.contains("code"));

        // Valid minimal Proof deserializes cleanly
        let parsed: PairingMessage =
            serde_json::from_str(r#"{"type":"proof","client_proof":"0123456789abcdef"}"#).unwrap();
        assert!(matches!(parsed, PairingMessage::Proof { .. }));

        // Any cleartext `code` or `hint` field on the wire MUST be rejected
        assert!(serde_json::from_str::<PairingMessage>(
            r#"{"type":"proof","client_proof":"0123456789abcdef","code":"ABCD1234"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<PairingMessage>(
            r#"{"type":"hello","client_nonce":"nonce-1","code":"ABCD1234"}"#
        )
        .is_err());
    }

    #[test]
    fn failed_attempts_lockout_and_destruction() {
        for session_count in 1..=MAX_PENDING_SESSIONS {
            let state = PairingState::new();
            let mut ids = Vec::new();
            for _ in 0..session_count {
                let r = start_pairing(
                    &state,
                    StartPairingRequest {
                        permission_level: "read".into(),
                        device_name: None,
                    },
                );
                ids.push(r.session_id);
            }
            assert_eq!(state.with_sessions(|s| s.sessions.len()), session_count);

            // First 4 failed attempts increment all pending sessions without locking
            for expected_count in 1..MAX_FAILED_ATTEMPTS {
                let is_locked = state.with_sessions(|s| s.record_failed_attempt());
                assert!(!is_locked);
                for id in &ids {
                    assert_eq!(
                        state.with_sessions(|s| s.sessions.get(id).unwrap().failed_attempts),
                        expected_count
                    );
                }
            }

            // 5th failed attempt locks and destroys all sessions that reached MAX_FAILED_ATTEMPTS
            let is_locked = state.with_sessions(|s| s.record_failed_attempt());
            assert!(is_locked);
            assert_eq!(state.with_sessions(|s| s.sessions.len()), 0);

            // Subsequent attempt on empty store returns false
            assert!(!state.with_sessions(|s| s.record_failed_attempt()));
        }
    }

    #[test]
    fn ip_rate_limiter_blocks_burst() {
        let mut limiter = IpRateLimiter::new(3, Duration::from_secs(60));
        let ip: IpAddr = "192.168.1.100".parse().unwrap();
        assert!(limiter.check_and_record(ip).is_ok());
        assert!(limiter.check_and_record(ip).is_ok());
        assert!(limiter.check_and_record(ip).is_ok());
        // 4th attempt should be blocked
        assert!(limiter.check_and_record(ip).is_err());
    }

    #[test]
    fn staggered_multi_session_lockout_evicts_at_threshold() {
        let mut sessions = PairingSessions::new();
        sessions.insert(PairingSession {
            id: "s1".to_string(),
            code: "AAAA1111".to_string(),
            created_at: Instant::now(),
            failed_attempts: 0,
            result: None,
        });

        // 2 failed attempts while only s1 is active
        assert!(!sessions.record_failed_attempt());
        assert!(!sessions.record_failed_attempt());
        assert_eq!(sessions.sessions.get("s1").unwrap().failed_attempts, 2);

        // s2 and s3 join while s1 already has 2 failures
        sessions.insert(PairingSession {
            id: "s2".to_string(),
            code: "BBBB2222".to_string(),
            created_at: Instant::now(),
            failed_attempts: 0,
            result: None,
        });
        sessions.insert(PairingSession {
            id: "s3".to_string(),
            code: "CCCC3333".to_string(),
            created_at: Instant::now(),
            failed_attempts: 0,
            result: None,
        });
        assert_eq!(sessions.sessions.len(), 3);

        // Next 2 failed attempts bring s1 -> 4, s2 -> 2, s3 -> 2
        assert!(!sessions.record_failed_attempt());
        assert!(!sessions.record_failed_attempt());
        assert_eq!(sessions.sessions.get("s1").unwrap().failed_attempts, 4);
        assert_eq!(sessions.sessions.get("s2").unwrap().failed_attempts, 2);
        assert_eq!(sessions.sessions.get("s3").unwrap().failed_attempts, 2);

        // Next failed attempt brings s1 -> 5 (evicted & locked!) while s2, s3 -> 3 (retained)
        assert!(sessions.record_failed_attempt());
        assert!(!sessions.sessions.contains_key("s1"));
        assert_eq!(sessions.sessions.get("s2").unwrap().failed_attempts, 3);
        assert_eq!(sessions.sessions.get("s3").unwrap().failed_attempts, 3);

        // 2 more failed attempts bring s2, s3 -> 5 (both evicted & locked!)
        assert!(!sessions.record_failed_attempt());
        assert!(sessions.record_failed_attempt());
        assert!(sessions.sessions.is_empty());
    }

    #[test]
    fn is_paired_device_id_in_conn_detects_registered_cli_and_ignores_desktop() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO paired_devices (id, name, token_hash, permission_level, created_at, last_seen_at)
             VALUES ('cli-uuid-42', 'OmniMusic CLI', 'hash42', 'playback', 1000, 1000)",
            [],
        )
        .unwrap();

        assert!(is_paired_device_id_in_conn(&conn, "cli-uuid-42"));
        assert!(is_paired_device_id_in_conn(&conn, "  cli-uuid-42  "));
        assert!(!is_paired_device_id_in_conn(&conn, "desktop"));
        assert!(!is_paired_device_id_in_conn(&conn, ""));
        assert!(!is_paired_device_id_in_conn(&conn, "browser-unpaired-id"));
    }
}
