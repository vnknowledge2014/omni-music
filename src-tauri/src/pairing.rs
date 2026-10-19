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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// Domain label for pairing key derivation.
const PAIR_DOMAIN: &[u8] = b"omnimusic-pair-v1";
const PROOF_CLIENT_LABEL: &[u8] = b"client";
const TOKEN_WRAP_LABEL: &[u8] = b"token-wrap";

/// Lifetime of a pairing session before it is garbage-collected.
const PAIRING_TTL: Duration = Duration::from_secs(5 * 60);

/// Length of the human-readable pairing code.
const CODE_LENGTH: usize = 8;

type HmacSha256 = Hmac<Sha256>;

/// Mutable pairing state kept in Tauri state.
#[derive(Clone)]
pub struct PairingState {
    inner: Arc<Mutex<PairingSessions>>,
}

impl PairingState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(PairingSessions::new())),
        }
    }

    fn with_sessions<F, T>(&self, f: F) -> T
    where
        F: FnOnce(&mut PairingSessions) -> T,
    {
        let mut sessions = self.inner.lock().unwrap();
        f(&mut sessions)
    }

    /// Look up a pending pairing session by its short human-readable code.
    pub fn find_session_by_code(&self, code: &str) -> Option<String> {
        self.with_sessions(|sessions| sessions.find_by_code(code))
    }
}

/// In-memory store of pending pairing sessions.
pub struct PairingSessions {
    sessions: HashMap<String, PairingSession>,
}

impl PairingSessions {
    fn new() -> Self {
        Self {
            sessions: HashMap::new(),
        }
    }

    fn sweep(&mut self) {
        let now = Instant::now();
        self.sessions
            .retain(|_, session| now.duration_since(session.created_at) < PAIRING_TTL);
    }

    fn insert(&mut self, session: PairingSession) {
        self.sweep();
        self.sessions.insert(session.id.clone(), session);
    }

    fn remove(&mut self, id: &str) -> Option<PairingSession> {
        self.sweep();
        self.sessions.remove(id)
    }

    fn find_by_code(&mut self, code: &str) -> Option<String> {
        self.sweep();
        self.sessions
            .values()
            .find(|s| s.code.eq_ignore_ascii_case(code))
            .map(|s| s.id.clone())
    }
}

/// A pending pairing session.
pub struct PairingSession {
    pub id: String,
    pub code: String,
    pub created_at: Instant,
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
#[serde(tag = "type")]
enum PairingMessage {
    #[serde(rename = "hello")]
    Hello { client_nonce: String },
    #[serde(rename = "challenge")]
    Challenge { server_nonce: String },
    #[serde(rename = "proof")]
    Proof { client_proof: String },
    #[serde(rename = "wrapped_token")]
    WrappedToken {
        ciphertext: String,
        nonce: String,
        device_id: String,
        permission_level: String,
    },
    #[serde(rename = "error")]
    Error { message: String },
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

/// Derive the transient session key from code, session id and nonces.
fn derive_session_key(
    code: &str,
    session_id: &str,
    client_nonce: &str,
    server_nonce: &str,
) -> [u8; 32] {
    let info = format!(
        "{}|{}|{}|{}",
        std::str::from_utf8(PAIR_DOMAIN).unwrap(),
        session_id,
        client_nonce,
        server_nonce
    );
    let hkdf = Hkdf::<Sha256>::new(Some(session_id.as_bytes()), code.as_bytes());
    let mut okm = [0u8; 32];
    hkdf.expand(info.as_bytes(), &mut okm)
        .expect("32-byte output is valid for HKDF-SHA256");
    okm
}

/// Derive the wrapping key used to encrypt the bearer token.
fn derive_token_wrap_key(session_key: &[u8; 32]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(TOKEN_WRAP_LABEL), session_key);
    let mut okm = [0u8; 32];
    hkdf.expand(b"", &mut okm)
        .expect("32-byte output is valid for HKDF-SHA256");
    okm
}

/// Compute the client proof the app expects.
fn client_proof(session_key: &[u8; 32], session_id: &str) -> String {
    let mut mac =
        <HmacSha256 as hmac::Mac>::new_from_slice(session_key).expect("HMAC accepts any key size");
    mac.update(PROOF_CLIENT_LABEL);
    mac.update(session_id.as_bytes());
    to_hex(&mac.finalize().into_bytes())
}

/// Verify a client proof.
fn verify_client_proof(session_key: &[u8; 32], session_id: &str, proof_hex: &str) -> bool {
    let expected = client_proof(session_key, session_id);
    constant_time_eq(&expected, proof_hex)
}

/// Encrypt a bearer token under the session-derived wrapping key.
fn wrap_token(session_key: &[u8; 32], token: &str) -> (Vec<u8>, Vec<u8>) {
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
/// This is invoked from the axum route. It owns the axum WebSocket stream.
pub async fn handle_pairing_socket(
    app: AppHandle,
    state: PairingState,
    session_id: String,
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
                )))
                .await;
            return;
        }
    };

    let hello: PairingMessage = match serde_json::from_str(&hello) {
        Ok(PairingMessage::Hello { client_nonce }) => PairingMessage::Hello { client_nonce },
        _ => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Invalid hello message",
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
                )))
                .await;
            return;
        }
    };

    let proof: String = match serde_json::from_str(&proof_msg) {
        Ok(PairingMessage::Proof { client_proof }) => client_proof,
        _ => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Invalid proof message",
                )))
                .await;
            return;
        }
    };

    // Verify proof and issue token.
    let result = {
        let mut sessions = state.inner.lock().unwrap();
        sessions.sweep();
        match sessions.sessions.get(&session_id) {
            Some(session) => {
                let PairingMessage::Hello { client_nonce } = hello else {
                    unreachable!("hello was already matched");
                };
                let session_key =
                    derive_session_key(&session.code, &session_id, &client_nonce, &server_nonce);
                if !verify_client_proof(&session_key, &session_id, &proof) {
                    None
                } else {
                    session.result.clone().map(|r| (r, session_key))
                }
            }
            None => None,
        }
    };

    match result {
        Some((pairing_result, session_key)) => {
            if let Err(e) = issue_device_token(&app, &pairing_result) {
                let _ = ws
                    .send(axum::extract::ws::Message::Binary(error_bytes(&e)))
                    .await;
                return;
            }
            let (ciphertext, nonce) = wrap_token(&session_key, &pairing_result.token);
            let response = PairingMessage::WrappedToken {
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

            // Remove the session so the code cannot be reused.
            state.with_sessions(|sessions| {
                sessions.remove(&session_id);
            });

            // Give the peer a moment to read the message before closing.
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        None => {
            let _ = ws
                .send(axum::extract::ws::Message::Binary(error_bytes(
                    "Invalid pairing code or expired session",
                )))
                .await;
        }
    }
}

fn error_bytes(message: &str) -> axum::body::Bytes {
    serde_json::to_vec(&PairingMessage::Error {
        message: message.to_string(),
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

/// Look up a device token hash and return its permission level if valid.
pub fn verify_device_token(app: &AppHandle, token: &str) -> Option<(String, String)> {
    let db_state = app.try_state::<crate::db::DbState>()?;
    let conn = db_state.conn.lock().ok()?;
    let hash = hash_token(token);
    let device = crate::db::get_paired_device_by_token_hash(&conn, &hash).ok()??;
    let _ = crate::db::touch_paired_device(&conn, &device.id);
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
    Ok(start_pairing(&*state, req))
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
        let k1 = derive_session_key("ABCD-1234", "s1", "nonce-a", "nonce-b");
        let k2 = derive_session_key("ABCD-1234", "s1", "nonce-a", "nonce-b");
        assert_eq!(k1, k2);
    }

    #[test]
    fn wrap_and_unwrap_roundtrip() {
        let key = derive_session_key("ABCD-1234", "s1", "nonce-a", "nonce-b");
        let (ct, nonce) = wrap_token(&key, "my-secret-token");
        let pt = unwrap_token(&key, &ct, &nonce).unwrap();
        assert_eq!(pt, "my-secret-token");
    }

    #[test]
    fn wrong_code_fails_unwrap() {
        let key = derive_session_key("ABCD-1234", "s1", "nonce-a", "nonce-b");
        let wrong_key = derive_session_key("WXYZ-9876", "s1", "nonce-a", "nonce-b");
        let (ct, nonce) = wrap_token(&key, "my-secret-token");
        assert!(unwrap_token(&wrong_key, &ct, &nonce).is_err());
    }
}
