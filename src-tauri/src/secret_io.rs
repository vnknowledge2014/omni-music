//! Atomic `0600` non-symlink secret file I/O (`SEC-040`, `TM-18`).
//!
//! Ensures secrets (`server_token`, `guest_token`, `llm_api_key`, `approval_ed25519.key`) are
//! written atomically with Unix mode `0o600` (zero `0o644` race window) and never read from or
//! written through symlinks or group/world-readable files.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gap_sec::vault::{VaultError, read_secret_file_bytes_strict};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Refuses symlinks and non-regular files at `path` if `path` currently exists.
fn ensure_not_symlink_or_non_file(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing symlinked secret file `{}` (SEC-040)",
                    path.display()
                ));
            }
            if !meta.file_type().is_file() {
                return Err(format!(
                    "refusing non-regular secret path `{}` (SEC-040)",
                    path.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "failed to inspect secret file `{}`: {err}",
            path.display()
        )),
    }
}

fn temp_secret_path(path: &Path) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("secret");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(".{base_name}.tmp.{}.{seq}", std::process::id())))
}

/// Atomically writes `bytes` to `path` with `0o600` permissions and zero `0o644` window (`SEC-040`).
///
/// Refuses symlinks at `path`, writes into a fresh `create_new(true)` + `mode(0o600)` sibling
/// temp file, `sync_all()`s it, and atomically `fs::rename`s it into place.
pub fn write_secret_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "failed to create secret directory `{}`: {err}",
                parent.display()
            )
        })?;
    }

    ensure_not_symlink_or_non_file(path)?;

    let tmp_path = temp_secret_path(path)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> Result<(), String> {
        let mut file = opts.open(&tmp_path).map_err(|err| {
            format!(
                "failed to create temporary secret file `{}`: {err}",
                tmp_path.display()
            )
        })?;
        file.write_all(bytes).map_err(|err| {
            format!(
                "failed to write temporary secret file `{}`: {err}",
                tmp_path.display()
            )
        })?;
        file.sync_all().map_err(|err| {
            format!(
                "failed to sync temporary secret file `{}`: {err}",
                tmp_path.display()
            )
        })?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = ensure_not_symlink_or_non_file(path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to atomically replace secret file `{}`: {err}",
            path.display()
        ));
    }

    Ok(())
}

/// Strictly reads raw secret bytes from `path`, refusing symlinks and files wider than `0o600` (`SEC-040`).
pub fn read_secret_file_strict(path: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("secret file `{}` not found", path.display())
        } else {
            format!("failed to stat secret file `{}`: {err}", path.display())
        }
    })?;

    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlinked secret file `{}` (SEC-040)",
            path.display()
        ));
    }
    if !meta.file_type().is_file() {
        return Err(format!(
            "refusing non-regular secret path `{}` (SEC-040)",
            path.display()
        ));
    }

    let secret = read_secret_file_bytes_strict(path).map_err(|err| match err {
        VaultError::InsecurePermissions { key, mode } => format!(
            "insecure permissions {mode:#05o} on secret file `{key}` (expected 0600 or stricter, SEC-040)"
        ),
        VaultError::InvalidKey { key } => {
            format!("refusing invalid or symlinked secret file `{key}` (SEC-040)")
        }
        other => format!("failed to read secret file `{}`: {other}", path.display()),
    })?;

    Ok(secret.expose_secret().to_vec())
}

/// Strictly reads a UTF-8 secret string from `path`, refusing symlinks and modes wider than `0o600`.
pub fn read_secret_file_string_strict(path: &Path) -> Result<String, String> {
    let bytes = read_secret_file_strict(path)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("secret file `{}` is not valid UTF-8", path.display()))?;
    Ok(text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn write_atomic_sets_0600_and_strict_read_accepts_it() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nested").join("api_key");

        write_secret_file_atomic(&path, b"sk-super-secret-token\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "secret file must be created directly as 0600");
        }

        // Overwrite atomically and ensure no sibling .tmp files remain.
        write_secret_file_atomic(&path, b"sk-rotated-secret-2\n").unwrap();
        assert_eq!(read_secret_file_string_strict(&path).unwrap(), "sk-rotated-secret-2");
        let entries: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok().and_then(|d| d.file_name().into_string().ok()))
            .collect();
        assert_eq!(entries, vec!["api_key"]);
    }

    #[cfg(unix)]
    #[test]
    fn strict_io_refuses_symlinks_and_0644_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = TempDir::new().unwrap();
        let real = dir.path().join("real_secret");
        write_secret_file_atomic(&real, b"real-value").unwrap();

        // 0o644 must be rejected by read_secret_file_strict / read_secret_file_string_strict.
        let wide = dir.path().join("wide_secret");
        fs::write(&wide, b"wide-value").unwrap();
        fs::set_permissions(&wide, fs::Permissions::from_mode(0o644)).unwrap();
        let err_wide = read_secret_file_strict(&wide).expect_err("0644 file must be refused");
        assert!(err_wide.contains("0644") || err_wide.contains("SEC-040"), "{err_wide}");

        // Symlink must be refused for both read and atomic write.
        let link = dir.path().join("link_secret");
        symlink(&real, &link).unwrap();
        let err_read = read_secret_file_strict(&link).expect_err("symlink read must be refused");
        assert!(err_read.contains("symlink"), "{err_read}");
        let err_write =
            write_secret_file_atomic(&link, b"overwrite").expect_err("symlink write must be refused");
        assert!(err_write.contains("symlink"), "{err_write}");
        assert_eq!(read_secret_file_string_strict(&real).unwrap(), "real-value");
    }
}
