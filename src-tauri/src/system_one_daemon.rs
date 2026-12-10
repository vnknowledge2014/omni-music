//! Local `@receptron/laya` System-1 daemon lifecycle.
//!
//! The daemon is an optional, opt-in fast-brain for the AI chat. When enabled,
//! Omni Music spawns `node laya_daemon.mjs` on desktop startup and stops it
//! when the main window closes. The script exposes the `/v1/systemone`
//! endpoint used by `crate::system_one`.
//!
//! Important: Omni Music never downloads `@receptron/laya` or its ~421 MB ONNX
//! model bundle unless the user explicitly installs `@receptron/laya` and turns
//! System-1 on. When enabled, `@receptron/laya` caches the ONNX bundle lazily
//! on first `/v1/systemone` inference into `{app_data_dir}/laya/model`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// Embedded copy of the daemon script so it works from a release .app bundle.
const LAYA_DAEMON_JS: &str = include_str!("../scripts/laya_daemon.mjs");

pub struct LayaDaemonState {
    /// Handle to the child process. Kept so we can kill it on shutdown.
    pub child: Mutex<Option<Child>>,
}

impl LayaDaemonState {
    pub fn new() -> Self {
        Self {
            child: Mutex::new(None),
        }
    }
}

impl Default for LayaDaemonState {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LayaDaemonState {
    fn drop(&mut self) {
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn daemon_script_path(app_data_dir: &Path) -> PathBuf {
    let dir = app_data_dir.join("laya");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("laya_daemon.mjs")
}

fn daemon_log_path(app_data_dir: &Path) -> PathBuf {
    let dir = app_data_dir.join("laya");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("daemon.log")
}

fn model_dir_path(app_data_dir: &Path) -> PathBuf {
    let dir = app_data_dir.join("laya").join("model");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn default_daemon_port() -> u16 {
    std::env::var("OMNI_LAYA_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8788u16)
}

/// Returns `Some(port)` when `system_one_url` points to a loopback Laya daemon
/// on our managed port, or `None` when the user configured an external server
/// (e.g. remote host or `openjev` on a different port).
pub fn managed_local_port_for_url(system_one_url: &str) -> Option<u16> {
    let expected_port = default_daemon_port();
    let parsed = reqwest::Url::parse(system_one_url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]") {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    if port == expected_port {
        Some(port)
    } else {
        None
    }
}

/// Locate `node` or `npm` reliably even inside a macOS GUI `.app` bundle
/// where `PATH` excludes Homebrew, Volta, fnm, and nvm directories.
pub fn find_node_binary(bin_name: &str) -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut extra_dirs = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        extra_dirs.push(home.join(".volta/bin"));
        extra_dirs.push(home.join(".local/share/fnm/aliases/default/bin"));
        extra_dirs.push(home.join(".fnm/aliases/default/bin"));
        extra_dirs.push(home.join(".asdf/shims"));
        extra_dirs.push(home.join(".mise/shims"));
        extra_dirs.push(home.join(".local/share/mise/shims"));

        let nvm_versions = home.join(".nvm/versions/node");
        if let Ok(entries) = std::fs::read_dir(&nvm_versions) {
            let mut version_dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            version_dirs.sort();
            version_dirs.reverse();
            for vdir in version_dirs {
                extra_dirs.push(vdir.join("bin"));
            }
        }
    }

    for dir in extra_dirs {
        let candidate = dir.join(bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn extract_entry_relpath(pkg_json: &serde_json::Value) -> Option<String> {
    if let Some(exports) = pkg_json.get("exports") {
        if let Some(s) = exports.as_str() {
            return Some(s.to_string());
        }
        let dot = exports.get(".").unwrap_or(exports);
        if let Some(s) = dot.as_str() {
            return Some(s.to_string());
        }
        for key in ["import", "node", "default"] {
            if let Some(val) = dot.get(key) {
                if let Some(s) = val.as_str() {
                    return Some(s.to_string());
                }
                if let Some(s) = val.get("default").and_then(|v| v.as_str()) {
                    return Some(s.to_string());
                }
            }
        }
    }
    for field in ["module", "main"] {
        if let Some(s) = pkg_json.get(field).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn resolve_entry_from_package_json(pkg_json_path: &Path) -> Option<PathBuf> {
    if !pkg_json_path.is_file() {
        return None;
    }
    let pkg_dir = pkg_json_path.parent()?;
    if let Ok(raw) = std::fs::read_to_string(pkg_json_path) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(rel) = extract_entry_relpath(&parsed) {
                let cleaned = rel.trim_start_matches("./");
                let candidate = pkg_dir.join(cleaned);
                if candidate.is_file() {
                    return std::fs::canonicalize(&candidate).ok().or(Some(candidate));
                }
            }
        }
    }
    for fallback in ["dist/index.js", "dist/index.mjs", "index.js", "index.mjs"] {
        let candidate = pkg_dir.join(fallback);
        if candidate.is_file() {
            return std::fs::canonicalize(&candidate).ok().or(Some(candidate));
        }
    }
    None
}

/// Resolve the concrete ESM entry file for `@receptron/laya` so `laya_daemon.mjs`
/// can import it directly even when executed from `{app_data_dir}/laya/`.
pub fn resolve_laya_entry(app_data_dir: Option<&Path>) -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("node_modules/@receptron/laya/package.json"),
        PathBuf::from("../node_modules/@receptron/laya/package.json"),
        PathBuf::from("../../node_modules/@receptron/laya/package.json"),
    ];
    #[cfg(debug_assertions)]
    {
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../node_modules/@receptron/laya/package.json"),
        );
    }
    if let Some(dir) = app_data_dir {
        candidates.push(dir.join("laya/node_modules/@receptron/laya/package.json"));
        candidates.push(dir.join("node_modules/@receptron/laya/package.json"));
    }

    for c in &candidates {
        if let Some(entry) = resolve_entry_from_package_json(c) {
            return Some(entry);
        }
    }

    if let Some(npm_bin) = find_node_binary("npm") {
        let mut npm_cmd = Command::new(&npm_bin);
        if let Some(bin_dir) = npm_bin.parent() {
            let current_path = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![bin_dir.to_path_buf()];
            paths.extend(std::env::split_paths(&current_path));
            if let Ok(joined) = std::env::join_paths(paths) {
                npm_cmd.env("PATH", joined);
            }
        }
        if let Ok(output) = npm_cmd
            .args(["root", "-g"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !root.is_empty() {
                let p = PathBuf::from(root).join("@receptron/laya/package.json");
                if let Some(entry) = resolve_entry_from_package_json(&p) {
                    return Some(entry);
                }
            }
        }
    }
    None
}

/// Best-effort check for whether `@receptron/laya` is resolvable by Node.
pub fn is_laya_installed_for_app(app: &AppHandle) -> bool {
    let app_dir = crate::effective_app_data_dir(app).ok();
    resolve_laya_entry(app_dir.as_deref()).is_some()
}

fn is_port_healthy_blocking(port: u16, timeout_ms: u64) -> bool {
    crate::gap_gateway::s1_transport::probe_http_health(
        &format!("http://127.0.0.1:{port}"),
        Duration::from_millis(timeout_ms),
    )
}

fn is_port_healthy(port: u16, timeout_ms: u64) -> bool {
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(move || is_port_healthy_blocking(port, timeout_ms))
            .join()
            .unwrap_or(false)
    } else {
        is_port_healthy_blocking(port, timeout_ms)
    }
}

/// Stop any previously spawned daemon owned by this process.
pub fn stop_daemon(app: &AppHandle) {
    if let Some(state) = app.try_state::<LayaDaemonState>() {
        if let Ok(mut guard) = state.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
                log::info!("[laya-daemon] stopped child process");
            }
        }
    }
}

/// Start the Laya daemon if it is not already running on the configured port.
/// Safe to call multiple times: it will skip if the port is already healthy.
/// Returns whether a daemon is now reachable on the configured port.
pub fn ensure_daemon_running(app: &AppHandle, port: u16) -> bool {
    // Health check first: another instance (or a manual one) may already be up.
    if is_port_healthy(port, 600) {
        log::info!("[laya-daemon] daemon already healthy on port {}", port);
        return true;
    }

    let app_data_dir = match crate::effective_app_data_dir(app) {
        Ok(d) => d,
        Err(e) => {
            log::warn!("[laya-daemon] cannot get app data dir: {}", e);
            return false;
        }
    };

    let Some(node_bin) = find_node_binary("node") else {
        log::warn!("[laya-daemon] `node` binary not found in PATH or standard macOS locations");
        return false;
    };

    let laya_entry = resolve_laya_entry(Some(&app_data_dir));
    if laya_entry.is_none() {
        log::warn!("[laya-daemon] `@receptron/laya` is not installed; skipping daemon spawn");
        return false;
    }

    // Make sure the script exists in the writable app data directory.
    let script_path = daemon_script_path(&app_data_dir);
    if let Err(e) = std::fs::write(&script_path, LAYA_DAEMON_JS) {
        log::warn!("[laya-daemon] failed to write daemon script: {}", e);
        return false;
    }

    let model_dir = model_dir_path(&app_data_dir);
    let log_path = daemon_log_path(&app_data_dir);

    let stdout_file = match std::fs::File::create(&log_path) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("[laya-daemon] failed to create daemon log {}: {}", log_path.display(), e);
            return false;
        }
    };
    let stderr_file = match stdout_file.try_clone() {
        Ok(f) => f,
        Err(e) => {
            log::warn!("[laya-daemon] failed to clone daemon log handle: {}", e);
            return false;
        }
    };

    let mut cmd = Command::new(&node_bin);
    cmd.arg(&script_path)
        .env("OMNI_LAYA_PORT", port.to_string())
        .env("OMNI_LAYA_MODEL_DIR", model_dir)
        .env("OMNI_LAYA_HOST", "127.0.0.1")
        .env("OMNI_PARENT_PID", std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));

    if let Some(entry_path) = laya_entry {
        cmd.env("OMNI_LAYA_ENTRY", entry_path);
    }

    log::info!(
        "[laya-daemon] spawning {} {}",
        node_bin.display(),
        script_path.display()
    );
    match cmd.spawn() {
        Ok(mut child) => {
            let deadline = Instant::now() + Duration::from_millis(2300);
            let mut healthy = false;
            while Instant::now() < deadline {
                if let Ok(Some(status)) = child.try_wait() {
                    let err_output = std::fs::read_to_string(&log_path)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    log::warn!(
                        "[laya-daemon] daemon exited early ({status}): {err_output}"
                    );
                    return false;
                }
                if is_port_healthy(port, 250) {
                    healthy = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }

            if !healthy {
                let _ = child.kill();
                let _ = child.wait();
                let err_output = std::fs::read_to_string(&log_path)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                log::warn!(
                    "[laya-daemon] daemon did not become healthy on port {port}: {err_output}"
                );
                return false;
            }

            if let Some(state) = app.try_state::<LayaDaemonState>() {
                if let Ok(mut guard) = state.child.lock() {
                    if let Some(mut prev) = guard.take() {
                        let _ = prev.kill();
                        let _ = prev.wait();
                    }
                    *guard = Some(child);
                }
            }
            true
        }
        Err(e) => {
            log::warn!("[laya-daemon] failed to spawn node: {}", e);
            false
        }
    }
}

/// Convenience: spawn only if enabled AND resolved provider is local `laya_daemon`, otherwise no-op.
pub fn maybe_start_for_app(app: &AppHandle) {
    let settings = crate::app_settings::load(app);
    if !settings.use_system_one {
        return;
    }
    let Ok(dir) = crate::effective_app_data_dir(app) else {
        return;
    };
    let kind = crate::gap_gateway::s1_transport::SystemOneProviderKind::from_str_lossy(
        &settings.system_one_provider,
    );
    let ollama_models = if kind == crate::gap_gateway::s1_transport::SystemOneProviderKind::Auto {
        crate::gap_gateway::s1_transport::discover_ollama_decision_models(
            crate::app_settings::DEFAULT_OLLAMA_SYSTEM_ONE_URL,
            Duration::from_millis(500),
        )
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let laya_installed = is_laya_installed_for_app(app);
    let resolved = crate::app_settings::resolve_system_one_config_in_dir(
        &dir,
        &settings,
        &ollama_models,
        laya_installed,
    );
    if resolved.effective_provider
        != crate::gap_gateway::s1_transport::SystemOneProviderKind::LayaDaemon
    {
        return;
    }
    if let Some(port) = managed_local_port_for_url(&resolved.endpoint) {
        let _ = ensure_daemon_running(app, port);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_managed_local_port_for_url() {
        let default_port = default_daemon_port();
        assert_eq!(
            managed_local_port_for_url(&format!("http://127.0.0.1:{default_port}/v1/systemone")),
            Some(default_port)
        );
        assert_eq!(
            managed_local_port_for_url(&format!("http://localhost:{default_port}/v1/systemone")),
            Some(default_port)
        );
        // External OpenJev or remote servers should NOT trigger local Laya daemon spawn
        assert_eq!(
            managed_local_port_for_url("http://127.0.0.1:8000/v1/systemone"),
            None
        );
        assert_eq!(
            managed_local_port_for_url("https://sys1.example.com/v1/systemone"),
            None
        );
    }

    #[test]
    fn test_extract_entry_relpath_variants() {
        let pkg1 = serde_json::json!({
            "exports": { ".": { "import": "./dist/index.mjs", "require": "./dist/index.cjs" } }
        });
        assert_eq!(
            extract_entry_relpath(&pkg1).as_deref(),
            Some("./dist/index.mjs")
        );

        let pkg2 = serde_json::json!({
            "main": "lib/laya.js"
        });
        assert_eq!(extract_entry_relpath(&pkg2).as_deref(), Some("lib/laya.js"));
    }
}
