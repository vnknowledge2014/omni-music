//! Persistent GAP SQLite WAL stores (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`)
//! and local Ed25519 approval keypair management (Guardrail 12).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gap_core::clock::{Clock, SystemClock};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_sec::crypto::{
    Ed25519SigningKey, Ed25519VerifyingKey, MlDsa65SigningKey, MlDsa65VerifyingKey,
};
use gap_store::audit::{AuditSequencerConfig, NonBlockingAuditSequencer};
use gap_store::idempotency::SqliteIdempotencyStore;
use gap_store::sqlite::{SqliteConfig, SqliteContextStore};
use gap_store::tasks::SqliteTaskStore;
use rand::RngCore;

/// Filename inside `{gap_dir}` holding the local persistent 32-byte Ed25519 seed for `ApprovalGate`.
pub const APPROVAL_KEY_FILENAME: &str = "approval_ed25519.key";

/// Filename inside `{gap_dir}` holding the local persistent 32-byte FIPS 204 `ML-DSA-65` seed
/// used to dual-sign the A2A `AgentCard` (`/.well-known/agent-card.json`).
pub const A2A_PQC_KEY_FILENAME: &str = "a2a_mldsa65.key";

/// Bundle of all 4 isolated SQLite WAL stores plus the gateway Ed25519 approval keypair and
/// persistent `ML-DSA-65` post-quantum A2A signing keypair.
///
/// Guardrail 12: `{gap_dir}/context.db`, `{gap_dir}/tasks.db`, `{gap_dir}/audit.db`, and
/// `{gap_dir}/idempotency.db` MUST remain 4 distinct SQLite WAL files so independent writers never
/// deadlock or contend against each other or `library.db`.
#[derive(Debug)]
pub struct OmniGapStores {
    pub gap_dir: PathBuf,
    pub context_db_path: PathBuf,
    pub tasks_db_path: PathBuf,
    pub audit_db_path: PathBuf,
    pub idempotency_db_path: PathBuf,
    pub approval_key_path: PathBuf,
    pub a2a_pqc_key_path: PathBuf,
    pub context: Arc<SqliteContextStore>,
    pub tasks: Arc<SqliteTaskStore>,
    pub audit: Arc<NonBlockingAuditSequencer>,
    pub idempotency: Arc<SqliteIdempotencyStore>,
    pub approval_signing_key: Ed25519SigningKey,
    pub approval_verifying_key: Ed25519VerifyingKey,
    pub a2a_pqc_signing_key: MlDsa65SigningKey,
    pub a2a_pqc_verifying_key: MlDsa65VerifyingKey,
}

impl OmniGapStores {
    /// Opens all 4 GAP SQLite WAL databases under `gap_dir` using [`SystemClock`].
    pub fn open_default(gap_dir: impl AsRef<Path>) -> GapResult<Self> {
        Self::open(gap_dir, Arc::new(SystemClock))
    }

    /// Opens all 4 GAP SQLite WAL databases under `gap_dir` and loads/generates the persistent
    /// Ed25519 approval keypair.
    pub fn open(gap_dir: impl AsRef<Path>, clock: Arc<dyn Clock>) -> GapResult<Self> {
        let gap_dir = gap_dir.as_ref().to_path_buf();
        fs::create_dir_all(&gap_dir).map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!(
                    "failed to create GAP directory `{}`: {err}",
                    gap_dir.display()
                ),
            )
        })?;

        let context_db_path = gap_dir.join("context.db");
        let tasks_db_path = gap_dir.join("tasks.db");
        let audit_db_path = gap_dir.join("audit.db");
        let idempotency_db_path = gap_dir.join("idempotency.db");
        let approval_key_path = gap_dir.join(APPROVAL_KEY_FILENAME);
        let a2a_pqc_key_path = gap_dir.join(A2A_PQC_KEY_FILENAME);

        let context =
            SqliteContextStore::open(SqliteConfig::new(&context_db_path), Arc::clone(&clock))
                .map_err(|err| {
                    GapError::new(
                        ErrorCode::Internal,
                        format!("failed to open GAP context.db: {err}"),
                    )
                })?;

        let tasks = SqliteTaskStore::open(&tasks_db_path).map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("failed to open GAP tasks.db: {err}"),
            )
        })?;

        let mut audit_cfg = AuditSequencerConfig::file(&audit_db_path);
        audit_cfg.sync_read_receipts = true;
        let audit = NonBlockingAuditSequencer::open_with_clock(audit_cfg, Arc::clone(&clock))
            .map_err(|err| {
                GapError::new(
                    ErrorCode::Internal,
                    format!("failed to open GAP audit.db sequencer: {err}"),
                )
            })?;

        let idempotency =
            SqliteIdempotencyStore::open_with_clock(&idempotency_db_path, clock).map_err(|err| {
                GapError::new(
                    ErrorCode::Internal,
                    format!("failed to open GAP idempotency.db: {err}"),
                )
            })?;

        let approval_signing_key = load_or_create_signing_key(&approval_key_path)?;
        let approval_verifying_key = approval_signing_key.verifying_key()?;
        let a2a_pqc_signing_key = load_or_create_mldsa65_key(&a2a_pqc_key_path)?;
        let a2a_pqc_verifying_key = a2a_pqc_signing_key.verifying_key();

        Ok(Self {
            gap_dir,
            context_db_path,
            tasks_db_path,
            audit_db_path,
            idempotency_db_path,
            approval_key_path,
            a2a_pqc_key_path,
            context: Arc::new(context),
            tasks: Arc::new(tasks),
            audit: Arc::new(audit),
            idempotency: Arc::new(idempotency),
            approval_signing_key,
            approval_verifying_key,
            a2a_pqc_signing_key,
            a2a_pqc_verifying_key,
        })
    }

    /// Flushes all pending Diamond MPSC audit entries to `audit.db`.
    pub fn flush_audit(&self) -> GapResult<()> {
        self.audit.flush().map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("failed to flush GAP audit sequencer: {err}"),
            )
        })
    }

    /// Reads the persistent 32-byte Ed25519 seed from [`Self::approval_key_path`] and returns
    /// its lowercase 64-hex encoding so `EmbeddedGateway` shares the exact same keypair.
    pub fn approval_signing_key_hex(&self) -> GapResult<String> {
        let bytes = crate::secret_io::read_secret_file_strict(&self.approval_key_path).map_err(
            |err| {
                GapError::new(
                    ErrorCode::Internal,
                    format!("failed to read Ed25519 approval key seed securely: {err}"),
                )
            },
        )?;
        if bytes.len() != 32 {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!(
                    "invalid Ed25519 key length at `{}`: expected 32 bytes, got {}",
                    self.approval_key_path.display(),
                    bytes.len()
                ),
            ));
        }
        Ok(gap_sec::crypto::hex_encode(&bytes))
    }
}

fn load_or_create_signing_key(path: &Path) -> GapResult<Ed25519SigningKey> {
    let seed = load_or_create_seed_32(path, "Ed25519 approval key")?;
    Ed25519SigningKey::from_seed(seed)
}

fn load_or_create_mldsa65_key(path: &Path) -> GapResult<MlDsa65SigningKey> {
    let seed = load_or_create_seed_32(path, "ML-DSA-65 A2A key")?;
    Ok(MlDsa65SigningKey::from_seed(&seed))
}

pub(crate) fn load_or_create_seed_32(path: &Path, label: &str) -> GapResult<[u8; 32]> {
    match fs::symlink_metadata(path) {
        Ok(_) => return read_seed_32_file(path, label),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(GapError::new(
                ErrorCode::Internal,
                format!("failed to inspect {label} at `{}`: {err}", path.display()),
            ));
        }
    }

    let mut seed = [0_u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);

    match create_key_file_exclusive(path, &seed) {
        Ok(()) => Ok(seed),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            // Concurrent startup created the key first; load that existing key instead.
            read_seed_32_file(path, label)
        }
        Err(err) => Err(GapError::new(
            ErrorCode::Internal,
            format!("failed to persist {label} at `{}`: {err}", path.display()),
        )),
    }
}

fn create_key_file_exclusive(path: &Path, seed: &[u8; 32]) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file = opts.open(path)?;
    file.write_all(seed)?;
    file.sync_all()?;
    Ok(())
}

fn read_seed_32_file(path: &Path, label: &str) -> GapResult<[u8; 32]> {
    let bytes = crate::secret_io::read_secret_file_strict(path).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!("failed to read {label} securely: {err}"),
        )
    })?;
    if bytes.len() != 32 {
        return Err(GapError::new(
            ErrorCode::ValidationError,
            format!(
                "invalid {label} length at `{}`: expected 32 bytes, got {}",
                path.display(),
                bytes.len()
            ),
        ));
    }
    let mut seed = [0_u8; 32];
    seed.copy_from_slice(&bytes);
    Ok(seed)
}

#[cfg(test)]
fn read_signing_key_file(path: &Path) -> GapResult<Ed25519SigningKey> {
    Ed25519SigningKey::from_seed(read_seed_32_file(path, "Ed25519 approval key")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_store::audit::AuditEntry;
    use tempfile::TempDir;

    #[test]
    fn signing_key_created_0600_and_reloaded() {
        let dir = TempDir::new().unwrap();
        let key_path = dir.path().join("approval_ed25519.key");
        let k1 = load_or_create_signing_key(&key_path).expect("create signing key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::symlink_metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let k2 = read_signing_key_file(&key_path).expect("reload 0600 signing key");
        assert_eq!(
            k1.verifying_key().unwrap().as_bytes(),
            k2.verifying_key().unwrap().as_bytes()
        );
    }

    #[test]
    fn mldsa65_key_and_audit_sequencer_persist_across_reopen() {
        use gap_store::audit::{AuditLog, AuditVerifyReport};

        let dir = TempDir::new().unwrap();
        let s1 = OmniGapStores::open_default(dir.path()).expect("open stores 1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::symlink_metadata(&s1.a2a_pqc_key_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let tenant_scope = crate::gap_gateway::omni_tenant_id().scope();
        let entry = AuditEntry {
            ts: gap_core::clock::Timestamp::from_unix_millis(1_760_000_000_000).unwrap(),
            actor_chain: vec!["desktop".to_owned()],
            action: "library.createPlaylist".to_owned(),
            resource: "playlist:1".to_owned(),
            decision: "ALLOW".to_owned(),
            details_json: "{}".to_owned(),
        };
        s1.audit
            .append(&tenant_scope, &entry)
            .expect("append audit via sequencer");
        s1.flush_audit().expect("flush audit sequencer");
        let pk1 = s1.a2a_pqc_verifying_key.as_bytes().to_vec();
        drop(s1);

        let s2 = OmniGapStores::open_default(dir.path()).expect("reopen stores 2");
        assert_eq!(s2.a2a_pqc_verifying_key.as_bytes(), pk1.as_slice());
        let report = s2
            .audit
            .verify(&tenant_scope, None)
            .expect("verify persisted audit chain");
        match report {
            AuditVerifyReport::Intact { head_seq, .. } => assert_eq!(head_seq, 1),
            other => panic!("expected intact audit chain, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn signing_key_refuses_symlinks_and_0644_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = TempDir::new().unwrap();
        let key_0644 = dir.path().join("insecure.key");
        fs::write(&key_0644, [7_u8; 32]).unwrap();
        fs::set_permissions(&key_0644, fs::Permissions::from_mode(0o644)).unwrap();

        let err_mode = load_or_create_signing_key(&key_0644).expect_err("0644 key must be refused");
        assert!(err_mode.message().contains("0644") || err_mode.message().contains("SEC-040"));

        let real = dir.path().join("real.key");
        let _ = load_or_create_signing_key(&real).unwrap();
        let link = dir.path().join("link.key");
        symlink(&real, &link).unwrap();
        let err_link = load_or_create_signing_key(&link).expect_err("symlink key must be refused");
        assert!(err_link.message().contains("symlink"));
    }
}
