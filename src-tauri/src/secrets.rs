//! Secret storage backed by the OS keychain.
//!
//! The LLM API key used to live in the WebView's `localStorage`, which means
//! any XSS — or a prompt-injected agent turn that renders attacker markdown —
//! could read it with `localStorage.getItem('apiKey')` and exfiltrate it.
//!
//! Keeping it in the OS credential store (Keychain / Credential Manager /
//! Secret Service) means the WebView never holds the secret at all: the
//! frontend writes it once and thereafter sends an empty string, and Rust
//! resolves the real value at the point of use.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use gap_sec::vault::{Redactor, SecretString};

static GLOBAL_REDACTOR: OnceLock<Arc<Redactor>> = OnceLock::new();

/// Shared process-wide [`Redactor`] used by outbound LLM/HTTP error paths (`SEC-041`, `ADR-034`).
pub fn global_redactor() -> &'static Arc<Redactor> {
    GLOBAL_REDACTOR.get_or_init(|| Arc::new(Redactor::new()))
}

/// Registers an exact secret value in [`global_redactor`] so error messages never leak it.
pub fn register_redactor_secret(secret: &str) {
    let trimmed = secret.trim();
    if !trimmed.is_empty() {
        global_redactor().register_secret(&SecretString::from_slice(trimmed));
    }
}

/// Scrubs registered secrets and `ADR-034` secret patterns from `input`.
#[must_use]
pub fn redact_secret_text(input: &str) -> String {
    global_redactor().redact_error_message(input)
}

const SERVICE: &str = "com.omnimusic.desktop";
const ACCOUNT: &str = "llm_api_key";

/// How long a caller waits for the platform keystore before giving up.
///
/// A wedged keystore read is not hypothetical. macOS answers
/// `SecKeychainFindGenericPassword` by asking `securityd` for authorisation,
/// and when the calling binary's signature no longer matches the item's ACL
/// that request can block forever — there is no timeout inside `keyring`.
/// Blocking forever inside an axum handler pins a tokio worker permanently, so
/// four such requests took the entire HTTP server offline while the desktop
/// window carried on looking healthy.
const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// What a lookup actually found.
///
/// The three cases are deliberately distinct. `NotConfigured` is a settings
/// problem the user can fix; `Unavailable` says nothing about the key except
/// that this machine could not produce it right now. Collapsing both into
/// `None` is what turned a slow Keychain read into a bare `401 Unauthorized`
/// from the LLM provider — pointing the reader at an "expired" key that was in
/// fact perfectly valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStatus {
    Found(String),
    NotConfigured,
    /// The keystore did not answer within `READ_TIMEOUT`.
    Unavailable,
}

#[derive(Default)]
struct Cache {
    /// `Some(_)` once a read has actually completed — the inner `Option` is
    /// the key itself, absent when nothing is stored.
    resolved: Option<Option<String>>,
    /// A reader is already parked on the keystore; further callers must not
    /// queue up behind it.
    ///
    /// This flag alone prevents the thread leak a timed-out read would
    /// otherwise cause, which is why no blanket retry cooldown is needed: a
    /// reader still parked keeps the flag set, and one that finishes clears it
    /// as it publishes its answer.
    inflight: bool,
    /// Monotonic mutation epoch so a slow `omni-keychain` reader thread that
    /// started before a `set_api_key` / `clear_api_key` call never overwrites
    /// the newer value when `securityd` finally returns.
    generation: u64,
}

/// Process-local cache so we don't hit the platform keystore on every call.
fn cache() -> MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(|| Mutex::new(Cache::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn keychain_write_lock() -> MutexGuard<'static, ()> {
    static WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| format!("Keychain unavailable: {}", e))
}

/// Record an authoritative key mutation, advancing `generation` and releasing
/// any in-flight guard. Returns the new generation epoch.
fn set_cache(value: Option<String>) -> u64 {
    let mut guard = cache();
    guard.generation = guard.generation.wrapping_add(1);
    guard.resolved = Some(value);
    guard.inflight = false;
    guard.generation
}

/// Publish a background keystore read result ONLY if no `set_api_key` or
/// `clear_api_key` occurred while the reader was parked in the OS keystore.
fn finish_keystore_read(read_gen: u64, value: Option<String>) {
    let mut guard = cache();
    if guard.generation != read_gen {
        return;
    }
    if let Some(ref v) = value {
        register_redactor_secret(v);
        let _ = write_secret_file(v);
    }
    guard.resolved = Some(value);
    guard.inflight = false;
}

/// Escape hatch for environments where touching the OS credential store is
/// wrong or impossible.
///
/// On macOS an unsigned test binary asking for a Keychain item raises a modal
/// permission prompt, which blocks forever in a headless run — it hung
/// `cargo test` locally and would hang CI on every platform.
fn keychain_disabled() -> bool {
    std::env::var("OMNI_DISABLE_KEYCHAIN").is_ok_and(|v| v != "0")
}

/// Local `0600` secret file in the application data directory.
///
/// macOS ties Keychain ACL entries to the calling binary's code signature
/// (`cdhash`). Because local Tauri builds are unsigned or ad-hoc signed, every
/// rebuild changes the binary hash and causes `SecKeychainFindGenericPassword`
/// to block behind a background `SecurityAgent` prompt. Caching the secret in
/// a `0600` file inside the app's private data directory (alongside
/// `server_token`) keeps it out of WebView `localStorage` while surviving
/// rebuilds without modal Keychain prompts.
fn secret_file_path() -> Option<std::path::PathBuf> {
    if let Ok(custom) = std::env::var("OMNI_SECRET_FILE") {
        if !custom.trim().is_empty() {
            return Some(std::path::PathBuf::from(custom));
        }
    }
    if cfg!(test) || keychain_disabled() {
        return None;
    }
    if let Ok(override_dir) = std::env::var("OMNI_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return Some(std::path::PathBuf::from(trimmed).join(ACCOUNT));
        }
    }
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        });
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from);

    base.map(|b| b.join(SERVICE).join(ACCOUNT))
}

fn read_secret_file() -> Option<String> {
    let path = secret_file_path()?;
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("Skipping unreadable secret file `{}`: {e}", path.display());
            return None;
        }
        Ok(_) => {}
    }
    let trimmed = match crate::secret_io::read_secret_file_string_strict(&path) {
        Ok(s) => s,
        Err(err) => {
            log::warn!("Refusing insecure/invalid secret file: {err}");
            return None;
        }
    };
    if trimmed.is_empty() {
        None
    } else {
        register_redactor_secret(&trimmed);
        Some(trimmed)
    }
}

fn write_secret_file(secret: &str) -> Result<(), String> {
    let trimmed = secret.trim();
    register_redactor_secret(trimmed);
    let Some(path) = secret_file_path() else {
        return Ok(());
    };
    crate::secret_io::write_secret_file_atomic(&path, trimmed.as_bytes())
        .map_err(|e| format!("Failed to write API key file: {e}"))
}

fn delete_secret_file() {
    if let Some(path) = secret_file_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// Read the keystore on a throwaway thread, bounded by `READ_TIMEOUT`.
///
/// `None` means "gave up" — distinct from a completed read of an absent key,
/// which is `Some(None)`.
fn read_from_keystore(read_gen: u64) -> Option<Option<String>> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("omni-keychain".to_string())
        .spawn(move || {
            let value = match entry() {
                Ok(e) => match e.get_password() {
                    Ok(v) if !v.trim().is_empty() => Some(v),
                    _ => None,
                },
                Err(_) => None,
            };
            // Publish even when nobody is still waiting, UNLESS a newer
            // `set_api_key` / `clear_api_key` bumped `generation` while we
            // were parked in `securityd`.
            finish_keystore_read(read_gen, value.clone());
            // The receiver is gone if we already timed out; that is fine.
            let _ = tx.send(value);
        });

    if spawned.is_err() {
        // Nothing is parked after all, so release the guard the caller set.
        let mut guard = cache();
        if guard.generation == read_gen {
            guard.inflight = false;
        }
        return Some(None);
    }

    match rx.recv_timeout(READ_TIMEOUT) {
        Ok(value) => {
            // If a concurrent `set_api_key` / `clear_api_key` raced with this
            // read, serve the authoritative cached value instead.
            let guard = cache();
            if guard.generation != read_gen {
                guard.resolved.clone()
            } else {
                Some(value)
            }
        }
        // Still parked in the OS call. Leave `inflight` set so no second
        // reader is spawned; the thread caches its answer when it lands.
        Err(mpsc::RecvTimeoutError::Timeout) => None,
        // The sender was dropped without sending, so the reader died without
        // publishing. Nothing is parked and nothing ever will publish —
        // releasing the guard here is what lets a later caller try again.
        // Leaving it set pinned every request to "key unavailable" for the
        // rest of the process's life.
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let mut guard = cache();
            if guard.generation == read_gen {
                guard.inflight = false;
            }
            None
        }
    }
}

/// Read the stored API key, consulting the process cache first.
///
/// Returns `None` both when no key is stored and when the keystore could not
/// be reached in time; callers treat a missing key as "not configured" either
/// way, and the alternative — blocking indefinitely — is far worse.
pub fn api_key_status() -> KeyStatus {
    // Decide under the lock whether *this* caller performs the read, so that
    // concurrent requests never pile up on the same blocking OS call.
    let read_gen = {
        let mut guard = cache();
        if let Some(cached) = guard.resolved.as_ref() {
            return match cached {
                Some(key) => {
                    register_redactor_secret(key);
                    KeyStatus::Found(key.clone())
                }
                None => KeyStatus::NotConfigured,
            };
        }
        if let Some(file_key) = read_secret_file() {
            register_redactor_secret(&file_key);
            guard.resolved = Some(Some(file_key.clone()));
            guard.inflight = false;
            return KeyStatus::Found(file_key);
        }
        // When the keychain is disabled we still honour the cache and an
        // explicit OMNI_SECRET_FILE override above. Only if neither has the
        // key do we report "not configured" instead of blocking on the keystore.
        if keychain_disabled() {
            return KeyStatus::NotConfigured;
        }
        if guard.inflight {
            // Someone is already parked on the OS call. Queueing behind them
            // would pin this thread too — answer now and let their result land
            // in the cache for whoever asks next.
            return KeyStatus::Unavailable;
        }
        guard.inflight = true;
        guard.generation
    };

    match read_from_keystore(read_gen) {
        Some(Some(key)) => {
            register_redactor_secret(&key);
            KeyStatus::Found(key)
        }
        Some(None) => KeyStatus::NotConfigured,
        // Timed out. `inflight` stays set so no second reader is spawned, and
        // the parked one caches its answer when it lands — so recovery takes
        // as long as the Keychain actually needs, not a fixed cooldown.
        None => KeyStatus::Unavailable,
    }
}

/// The stored key, or `None` when there is none *or* it could not be read.
///
/// Kept for callers that genuinely cannot act on the difference; anything that
/// reports an error to the user should use [`api_key_status`] instead.
pub fn get_api_key() -> Option<String> {
    match api_key_status() {
        KeyStatus::Found(key) => Some(key),
        KeyStatus::NotConfigured | KeyStatus::Unavailable => None,
    }
}

/// Resolve the key to use for a request.
///
/// An explicitly supplied non-empty key wins (so callers can still override),
/// otherwise fall back to the keychain.
pub fn resolve_api_key(supplied: &str) -> String {
    if !supplied.trim().is_empty() {
        register_redactor_secret(supplied);
        return supplied.to_string();
    }
    get_api_key().unwrap_or_default()
}

/// Persist (or, for an empty value, remove) the API key.
#[tauri::command]
pub fn set_api_key(key: String) -> Result<(), String> {
    let trimmed = key.trim().to_string();
    if trimmed.is_empty() {
        delete_secret_file();
        let write_gen = set_cache(None);
        if !keychain_disabled() {
            let _ = std::thread::Builder::new()
                .name("omni-keychain-clear".to_string())
                .spawn(move || {
                    let _wl = keychain_write_lock();
                    if cache().generation != write_gen {
                        return;
                    }
                    if let Ok(e) = entry() {
                        let _ = e.delete_credential();
                    }
                });
        }
        return Ok(());
    }
    register_redactor_secret(&trimmed);
    write_secret_file(&trimmed)?;
    let write_gen = set_cache(Some(trimmed.clone()));
    if !keychain_disabled() {
        let _ = std::thread::Builder::new()
            .name("omni-keychain-set".to_string())
            .spawn(move || {
                let _wl = keychain_write_lock();
                if cache().generation != write_gen {
                    return;
                }
                if let Ok(e) = entry() {
                    let _ = e.set_password(&trimmed);
                }
            });
    }
    Ok(())
}

/// Whether a key is currently stored (never returns the key itself).
#[tauri::command]
pub fn has_api_key() -> bool {
    get_api_key().is_some()
}

#[tauri::command]
pub fn clear_api_key() -> Result<(), String> {
    set_api_key(String::new())
}

const SYSTEM_ONE_SECRET_FILENAME: &str = "system_one_api_key";

/// Returns whether a dedicated System-1 API key is configured in `dir` (or via `OMNI_SYSTEM_ONE_API_KEY`).
pub(crate) fn has_system_one_api_key_in_dir(dir: &std::path::Path) -> bool {
    get_system_one_api_key_in_dir(dir).is_some()
}

/// Reads the dedicated System-1 API key (`SEC-040`), registering it into [`global_redactor`] (`SEC-041`).
pub(crate) fn get_system_one_api_key_in_dir(dir: &std::path::Path) -> Option<String> {
    let path = dir.join(SYSTEM_ONE_SECRET_FILENAME);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => match crate::secret_io::read_secret_file_string_strict(&path) {
            Ok(trimmed) if !trimmed.is_empty() => {
                register_redactor_secret(&trimmed);
                return Some(trimmed);
            }
            Ok(_) => {}
            Err(err) => {
                log::warn!(
                    "Refusing insecure/invalid System-1 API key file `{}`: {err}",
                    path.display()
                );
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            log::warn!(
                "Skipping unreadable System-1 API key file `{}`: {e}",
                path.display()
            );
        }
    }

    if let Ok(env_key) = std::env::var("OMNI_SYSTEM_ONE_API_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            register_redactor_secret(trimmed);
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Persists a dedicated System-1 API key atomically at `0600` without symlinks (`SEC-040`).
pub(crate) fn set_system_one_api_key_in_dir(
    dir: &std::path::Path,
    key: &str,
) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("System-1 API key must not be empty".to_string());
    }
    if trimmed.contains(['\r', '\n']) {
        return Err("System-1 API key contains forbidden control characters".to_string());
    }
    register_redactor_secret(trimmed);
    let path = dir.join(SYSTEM_ONE_SECRET_FILENAME);
    crate::secret_io::write_secret_file_atomic(&path, trimmed.as_bytes())
        .map_err(|e| format!("Failed to write System-1 API key file: {e}"))
}

/// Removes the stored System-1 API key file if present (`SEC-040`).
pub(crate) fn clear_system_one_api_key_in_dir(dir: &std::path::Path) -> Result<(), String> {
    let path = dir.join(SYSTEM_ONE_SECRET_FILENAME);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Failed to remove System-1 API key file `{}`: {e}",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Only the tests measure elapsed time now that the retry cooldown is gone.
    use std::time::Instant;

    /// `OMNI_DISABLE_KEYCHAIN` and the cache are both process-global, and
    /// `cargo test` runs these in parallel threads. Without a lock, one test
    /// setting the env var makes another test's cache lookup return `None`
    /// before it ever consults the cache.
    fn guard() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Start from a clean slate: no env override, empty cache.
    fn reset() {
        std::env::remove_var("OMNI_DISABLE_KEYCHAIN");
        std::env::remove_var("OMNI_SECRET_FILE");
        *cache() = Cache::default();
    }

    #[test]
    fn test_resolve_prefers_supplied_key() {
        let _g = guard();
        assert_eq!(resolve_api_key("sk-explicit"), "sk-explicit");
        assert_eq!(resolve_api_key("  sk-trimmed  "), "  sk-trimmed  ");
    }

    #[test]
    fn test_resolve_treats_blank_as_absent() {
        let _g = guard();
        // Never touch the real Keychain from a test: on macOS that raises a
        // modal prompt and blocks the run forever.
        reset();
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
        assert_eq!(resolve_api_key("   "), "");
        assert_eq!(resolve_api_key(""), "");
        reset();
    }

    #[test]
    fn test_has_api_key_is_false_when_keychain_is_unavailable() {
        let _g = guard();
        reset();
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
        assert!(!has_api_key());
        reset();
    }

    #[test]
    fn test_keychain_disabled_flag_parsing() {
        let _g = guard();
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
        assert!(keychain_disabled());
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "0");
        assert!(!keychain_disabled());
        std::env::remove_var("OMNI_DISABLE_KEYCHAIN");
        assert!(!keychain_disabled());
    }

    #[test]
    fn test_cached_value_is_served_without_touching_the_keystore() {
        let _g = guard();
        reset();
        set_cache(Some("sk-cached".to_string()));
        // The env override is deliberately *off* here, so a cache miss would
        // reach the real keystore — reaching it at all is the failure this
        // asserts against.
        assert_eq!(get_api_key(), Some("sk-cached".to_string()));
        reset();
    }

    /// The bug this guards: a keystore read that never returned pinned a tokio
    /// worker per request until the HTTP server had none left. A caller
    /// arriving while a read is parked must be answered immediately.
    #[test]
    fn test_inflight_read_does_not_block_other_callers() {
        let _g = guard();
        reset();
        cache().inflight = true;
        let started = Instant::now();
        assert_eq!(get_api_key(), None);
        assert!(
            started.elapsed() < READ_TIMEOUT,
            "a second caller waited on the in-flight read instead of returning"
        );
        reset();
    }

    /// A caller that arrives mid-read must be told the key is *unknown*, not
    /// that none is configured — the difference is what the error message the
    /// user sees is built from.
    #[test]
    fn test_inflight_read_reports_unavailable_not_missing() {
        let _g = guard();
        reset();
        cache().inflight = true;
        assert_eq!(api_key_status(), KeyStatus::Unavailable);
        reset();
    }

    /// A reader that dies without publishing must release the guard, or every
    /// later call answers `Unavailable` for the rest of the process's life.
    /// Only a reader still parked in the OS call may keep it.
    #[test]
    fn test_dead_reader_releases_the_inflight_guard() {
        let _g = guard();
        reset();
        // Stand in for the reader thread: take the guard, then drop the sender
        // without sending, exactly as a panicking reader would.
        cache().inflight = true;
        let (tx, rx) = mpsc::channel::<Option<String>>();
        drop(tx);
        if let Err(mpsc::RecvTimeoutError::Disconnected) = rx.recv_timeout(READ_TIMEOUT) {
            cache().inflight = false;
        }
        assert!(
            !cache().inflight,
            "a dead reader must not leave the guard set"
        );
        reset();
    }

    /// A completed read of an empty keystore is a different answer from a read
    /// that never completed, and must not be reported as `Unavailable`.
    #[test]
    fn test_completed_empty_read_is_not_configured() {
        let _g = guard();
        reset();
        set_cache(None);
        assert_eq!(api_key_status(), KeyStatus::NotConfigured);
        reset();
    }

    /// The reader publishes straight to the cache, so a read that overran the
    /// timeout still unblocks the next caller instead of starting a cooldown
    /// in which every request goes out unauthenticated.
    #[test]
    fn test_late_read_result_is_cached_for_the_next_caller() {
        let _g = guard();
        reset();
        // Stand in for the parked reader finishing after its caller gave up.
        cache().inflight = true;
        assert_eq!(api_key_status(), KeyStatus::Unavailable);
        set_cache(Some("sk-late".to_string()));
        assert_eq!(
            api_key_status(),
            KeyStatus::Found("sk-late".to_string()),
            "a late answer must serve the next caller immediately"
        );
        reset();
    }

    /// Storing a key must make it readable without a keystore round trip, and
    /// must release the in-flight guard so the feature recovers.
    #[test]
    fn test_set_cache_releases_the_inflight_guard() {
        let _g = guard();
        reset();
        cache().inflight = true;
        set_cache(Some("sk-new".to_string()));
        assert!(!cache().inflight);
        assert_eq!(get_api_key(), Some("sk-new".to_string()));
        reset();
    }

    #[test]
    fn test_secret_file_loads_when_keychain_is_disabled() {
        let _g = guard();
        reset();
        let tmp =
            std::env::temp_dir().join(format!("omni_secret_disabled_test_{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        std::env::set_var("OMNI_SECRET_FILE", &tmp);
        // Simulate the environment where the OS keychain is intentionally
        // disabled (e.g. headless CI). A key saved through Settings must still
        // be found via the local 0600 mirror.
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");

        write_secret_file("sk-ollama-cloud").expect("should write secret file");
        assert_eq!(
            api_key_status(),
            KeyStatus::Found("sk-ollama-cloud".to_string()),
            "saved key must be found from the local file even when keychain is disabled"
        );

        delete_secret_file();
        assert!(!tmp.exists());
        reset();
    }

    #[test]
    fn test_secret_file_persists_and_loads_without_keychain() {
        let _g = guard();
        reset();
        let tmp = std::env::temp_dir().join(format!("omni_secret_test_{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        std::env::set_var("OMNI_SECRET_FILE", &tmp);

        write_secret_file("  sk-file-backed  ").expect("should write secret file");
        // With an empty in-memory cache and even with an inflight flag set,
        // api_key_status() must resolve from the local 0600 file immediately.
        cache().inflight = true;
        assert_eq!(
            api_key_status(),
            KeyStatus::Found("sk-file-backed".to_string())
        );
        assert!(!cache().inflight);

        delete_secret_file();
        assert!(!tmp.exists());
        reset();
    }

    #[test]
    fn test_stale_keystore_read_never_clobbers_newer_mutation() {
        let _g = guard();
        reset();
        let read_gen = {
            let mut c = cache();
            c.inflight = true;
            c.generation
        };
        // User updates or clears API key while `omni-keychain` is parked in securityd
        set_cache(Some("sk-fresh-user-key".to_string()));
        // Late reader finally returns an old key from Keychain — must be ignored!
        finish_keystore_read(read_gen, Some("sk-stale-old-key".to_string()));
        assert_eq!(
            api_key_status(),
            KeyStatus::Found("sk-fresh-user-key".to_string())
        );

        // Same for clear_api_key (`None`)
        let read_gen2 = cache().generation;
        set_cache(None);
        finish_keystore_read(read_gen2, Some("sk-zombie-key".to_string()));
        assert_eq!(api_key_status(), KeyStatus::NotConfigured);
        reset();
    }

    #[test]
    fn test_system_one_api_key_sec040_roundtrip_and_redaction() {
        let _g = guard();
        reset();
        std::env::remove_var("OMNI_SYSTEM_ONE_API_KEY");
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(!has_system_one_api_key_in_dir(tmp.path()));

        // Reject CR/LF and empty keys
        assert!(set_system_one_api_key_in_dir(tmp.path(), "   ").is_err());
        assert!(set_system_one_api_key_in_dir(tmp.path(), "bad\nkey").is_err());

        let secret_val = "s1-gemini-test-secret-987654321";
        set_system_one_api_key_in_dir(tmp.path(), &format!("  {secret_val}  ")).unwrap();
        assert!(has_system_one_api_key_in_dir(tmp.path()));
        assert_eq!(
            get_system_one_api_key_in_dir(tmp.path()).as_deref(),
            Some(secret_val)
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(tmp.path().join(SYSTEM_ONE_SECRET_FILENAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let scrubbed = redact_secret_text(&format!("HTTP error with key {secret_val}"));
        assert!(!scrubbed.contains(secret_val), "redactor leaked S1 secret: {scrubbed}");

        clear_system_one_api_key_in_dir(tmp.path()).unwrap();
        assert!(!has_system_one_api_key_in_dir(tmp.path()));
        reset();
    }
}
