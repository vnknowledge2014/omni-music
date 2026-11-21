//! Persistent GAP SQLite WAL stores (`context.db`, `tasks.db`, `audit.db`, `idempotency.db`)
//! and local Ed25519 approval keypair management (Guardrail 12).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gap_core::clock::{Clock, SystemClock};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_sec::crypto::{Ed25519SigningKey, Ed25519VerifyingKey};
use gap_store::audit::{SqliteAuditConfig, SqliteAuditLog};
use gap_store::idempotency::SqliteIdempotencyStore;
use gap_store::sqlite::{SqliteConfig, SqliteContextStore};
use gap_store::tasks::SqliteTaskStore;
use rand::RngCore;

/// Filename inside `{gap_dir}` holding the local persistent 32-byte Ed25519 seed for `ApprovalGate`.
pub const APPROVAL_KEY_FILENAME: &str = "approval_ed25519.key";

/// Bundle of all 4 isolated SQLite WAL stores plus the gateway Ed25519 approval keypair.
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
    pub context: Arc<SqliteContextStore>,
    pub tasks: Arc<SqliteTaskStore>,
    pub audit: Arc<SqliteAuditLog>,
    pub idempotency: Arc<SqliteIdempotencyStore>,
    pub approval_signing_key: Ed25519SigningKey,
    pub approval_verifying_key: Ed25519VerifyingKey,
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

        let audit = SqliteAuditLog::open_with_clock(
            SqliteAuditConfig::file(&audit_db_path),
            Arc::clone(&clock),
        )
        .map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("failed to open GAP audit.db: {err}"),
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

        Ok(Self {
            gap_dir,
            context_db_path,
            tasks_db_path,
            audit_db_path,
            idempotency_db_path,
            approval_key_path,
            context: Arc::new(context),
            tasks: Arc::new(tasks),
            audit: Arc::new(audit),
            idempotency: Arc::new(idempotency),
            approval_signing_key,
            approval_verifying_key,
        })
    }
}

fn load_or_create_signing_key(path: &Path) -> GapResult<Ed25519SigningKey> {
    if path.exists() {
        return read_signing_key_file(path);
    }

    let mut seed = [0_u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);

    match create_key_file_exclusive(path, &seed) {
        Ok(()) => Ed25519SigningKey::from_seed(seed),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            // Concurrent startup created the key first; load that existing key instead.
            read_signing_key_file(path)
        }
        Err(err) => Err(GapError::new(
            ErrorCode::Internal,
            format!(
                "failed to persist Ed25519 approval key at `{}`: {err}",
                path.display()
            ),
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

fn read_signing_key_file(path: &Path) -> GapResult<Ed25519SigningKey> {
    let bytes = fs::read(path).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!(
                "failed to read Ed25519 approval key at `{}`: {err}",
                path.display()
            ),
        )
    })?;
    if bytes.len() != 32 {
        return Err(GapError::new(
            ErrorCode::ValidationError,
            format!(
                "invalid Ed25519 key length at `{}`: expected 32 bytes, got {}",
                path.display(),
                bytes.len()
            ),
        ));
    }
    let mut seed = [0_u8; 32];
    seed.copy_from_slice(&bytes);
    Ed25519SigningKey::from_seed(seed)
}
