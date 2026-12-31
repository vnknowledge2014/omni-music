//! Async `EgressGuard`-pinned `gap_net::HttpClient` implementing `gap_s1::DecisionHttpTransport`
//! (`ADR-033`, `SEC-075`, `SEC-112`, Guardrail 9).
//!
//! Uses a dedicated single-worker Tokio async I/O runtime driving `gap_net::HttpClient` with
//! `max_redirects = 0`, single-lookup DNS pinning, and pure-Rust `X25519MLKEM768` hybrid PQC TLS 1.3.
//! Cleartext HTTP and loopback targets are permitted ONLY when the endpoint host is explicitly
//! `localhost`, `127.0.0.1`, or `[::1]`; loopback/RFC1918/link-local/metadata DNS-rebinding on any
//! other host is blocked fail-closed.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::sync::{Arc, OnceLock, RwLock, Weak, mpsc};
use std::time::{Duration, Instant};

use gap_core::context::RequestContext;
use gap_core::decision::{
    DecideBatchRequest, DecisionAnswerView, DecisionBatchView, DecisionEvaluationService,
    DecisionProbabilityView, DecisionQuestionKind, DecisionStatus,
};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_core::secret::SecretString;
use gap_core::traits::BoxFuture;
use gap_net::{GapNetError, HttpClient, HttpRequest, PqcTlsMode, TlsClientConfig};
use gap_route::GroupOption;
use gap_route::s1_adapter::DecisionBackend;
use gap_s1::{
    DecisionBatchResponse, DecisionHttpResponse, DecisionHttpTransport, DecisionQuestion,
    GEMINI_DECISION_2_DEFAULT_MODEL, GeminiDecisionBackend, GeminiDecisionConfig,
    JEV_DEFAULT_MODEL, JEV_LTS_DEFAULT_MODEL, JevBackend, JevConfig, LAYA_SERVE_DEFAULT_MODEL,
    LayaServeBackend, LayaServeConfig, MultiHeadDecisionBackend, RECEPTON_LAYA_DEFAULT_MODEL,
    ReceptronLayaBackend, ReceptronLayaConfig, softmax_logits,
};
use gap_sec::egress::{
    DnsResolver, EgressGuard, EgressPolicy, Scheme, StdDnsResolver, parse_target_url,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime, RuntimeFlavor};

/// Default maximum response payload read from System-1 endpoints (`4 MiB`).
pub const DEFAULT_S1_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Default path suffix configured for `@receptron/laya` HTTP System-1 servers (`/v1/systemone`).
pub const OMNI_LAYA_PATH_SUFFIX: &str = "/v1/systemone";

const SYSTEM_CA_BUNDLE_PATHS: &[&str] = &[
    "/etc/ssl/cert.pem",
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/certs/ca-bundle.crt",
];

#[derive(Debug)]
struct IoRuntimeGuard(Option<Runtime>);

impl Drop for IoRuntimeGuard {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

/// Loads the host system CA trust bundle PEM (or `SSL_CERT_FILE`) without pulling `webpki-roots`.
pub(crate) fn resolve_system_ca_bundle_pem() -> Option<Vec<u8>> {
    if let Some(env_path) = std::env::var_os("SSL_CERT_FILE") {
        if !env_path.is_empty() {
            if let Ok(bytes) = fs::read(&env_path) {
                if !bytes.is_empty() {
                    return Some(bytes);
                }
            }
        }
    }
    for path in SYSTEM_CA_BUNDLE_PATHS {
        if let Ok(bytes) = fs::read(path) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }
    None
}

/// Builds a hybrid PQC (`X25519MLKEM768` + TLS 1.3 `ring`) client config from system CA roots.
pub(crate) fn build_hybrid_pqc_tls_config() -> Result<TlsClientConfig, GapError> {
    let bundle = resolve_system_ca_bundle_pem().ok_or_else(|| {
        GapError::new(
            ErrorCode::DiscoveryDegraded,
            "missing readable system CA bundle for outbound PQC TLS",
        )
    })?;
    TlsClientConfig::from_pem_bundle_with_pqc(&bundle, None, None, PqcTlsMode::HybridPreferred)
        .map_err(|err| {
            GapError::new(
                ErrorCode::DiscoveryDegraded,
                format!("failed to build outbound PQC TLS config: {err}"),
            )
        })
}

fn cached_pqc_tls_config() -> Option<TlsClientConfig> {
    static TLS_CFG: OnceLock<Option<TlsClientConfig>> = OnceLock::new();
    TLS_CFG
        .get_or_init(|| build_hybrid_pqc_tls_config().ok())
        .clone()
}

/// Builds an [`EgressPolicy`] allowing loopback ONLY when the URL host is explicitly
/// `localhost`, `127.0.0.1`, or `[::1]`, and denying all redirects (`max_redirects = 0`).
pub(crate) fn build_s1_egress_policy(raw_url: &str, timeout: Duration) -> GapResult<(EgressPolicy, Scheme)> {
    let trimmed = raw_url.trim();
    let parsed = parse_target_url(trimmed).map_err(|err| {
        GapError::new(
            ErrorCode::DiscoveryDegraded,
            format!("System-1 URL rejected by egress guard: {err}"),
        )
    })?;

    let is_explicit_loopback =
        matches!(parsed.normalized_host.as_str(), "localhost" | "127.0.0.1" | "::1");
    let mut policy = if is_explicit_loopback {
        EgressPolicy::for_branch(trimmed, true, &[] as &[&str]).map_err(|err| {
            GapError::new(
                ErrorCode::DiscoveryDegraded,
                format!("System-1 egress policy error: {err}"),
            )
        })?
    } else {
        EgressPolicy::default()
    };
    policy.max_redirects = 0;
    policy.connect_timeout = timeout;
    Ok((policy, parsed.scheme))
}

/// Non-blocking `gap_net::HttpClient` + `EgressGuard`-pinned [`DecisionHttpTransport`] supporting
/// HTTP (explicit loopback only) and PQC TLS 1.3 HTTPS.
#[derive(Debug, Clone)]
pub struct ReqwestDecisionTransport {
    tls: Option<TlsClientConfig>,
    io_rt: Arc<IoRuntimeGuard>,
    max_response_bytes: usize,
}

impl ReqwestDecisionTransport {
    /// Builds a new [`ReqwestDecisionTransport`] with redirect suppression and PQC TLS support.
    pub fn new() -> GapResult<Self> {
        Self::with_max_response_bytes(DEFAULT_S1_MAX_RESPONSE_BYTES)
    }

    /// Builds a new [`ReqwestDecisionTransport`] enforcing `max_response_bytes` cap.
    pub fn with_max_response_bytes(max_response_bytes: usize) -> GapResult<Self> {
        let io_rt = RuntimeBuilder::new_multi_thread()
            .worker_threads(1)
            .thread_name("omni-s1-http")
            .enable_all()
            .build()
            .map_err(|err| {
                GapError::new(
                    ErrorCode::Internal,
                    format!("failed to initialize dedicated System-1 HTTP runtime: {err}"),
                )
            })?;

        Ok(Self {
            tls: cached_pqc_tls_config(),
            io_rt: Arc::new(IoRuntimeGuard(Some(io_rt))),
            max_response_bytes: max_response_bytes.max(1024),
        })
    }

    /// Direct async `POST` execution using [`gap_net::HttpClient`] + [`EgressGuard`] over [`StdDnsResolver`].
    pub async fn post_json_async(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        json_body: &str,
        timeout: Duration,
    ) -> GapResult<DecisionHttpResponse> {
        self.post_json_async_with_resolver(url, extra_headers, json_body, timeout, StdDnsResolver)
            .await
    }

    /// Direct async `GET` execution using [`gap_net::HttpClient`] + [`EgressGuard`] over [`StdDnsResolver`].
    pub async fn get_json_async(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        timeout: Duration,
    ) -> GapResult<DecisionHttpResponse> {
        self.get_json_async_with_resolver(url, extra_headers, timeout, StdDnsResolver)
            .await
    }

    /// Direct async `GET` execution using an explicit [`DnsResolver`].
    pub async fn get_json_async_with_resolver<R>(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        timeout: Duration,
        resolver: R,
    ) -> GapResult<DecisionHttpResponse>
    where
        R: DnsResolver + Clone + Send + Sync + 'static,
    {
        self.send_json_async_with_resolver(url, extra_headers, None, timeout, resolver)
            .await
    }

    /// Direct async `POST` execution using an explicit [`DnsResolver`] (enables deterministic
    /// DNS-rebinding regression tests without network calls).
    pub async fn post_json_async_with_resolver<R>(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        json_body: &str,
        timeout: Duration,
        resolver: R,
    ) -> GapResult<DecisionHttpResponse>
    where
        R: DnsResolver + Clone + Send + Sync + 'static,
    {
        self.send_json_async_with_resolver(url, extra_headers, Some(json_body), timeout, resolver)
            .await
    }

    async fn send_json_async_with_resolver<R>(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        json_body: Option<&str>,
        timeout: Duration,
        resolver: R,
    ) -> GapResult<DecisionHttpResponse>
    where
        R: DnsResolver + Clone + Send + Sync + 'static,
    {
        let trimmed_url = url.trim();
        let (policy, scheme) = build_s1_egress_policy(trimmed_url, timeout)?;

        let guard = EgressGuard::with_resolver(policy.clone(), resolver.clone());
        let pinned = guard.check_and_pin(trimmed_url).map_err(|err| {
            GapError::new(
                ErrorCode::DiscoveryDegraded,
                format!("System-1 egress denied: {err}"),
            )
        })?;

        let tls = match scheme {
            Scheme::Https => Some(
                self.tls
                    .clone()
                    .map_or_else(build_hybrid_pqc_tls_config, Ok)?,
            ),
            Scheme::Http => None,
        };

        let mut net_req = match json_body {
            Some(body) => HttpRequest::post(trimmed_url.to_owned(), body.as_bytes().to_vec())
                .with_header_str("content-type", "application/json")
                .map_err(|err| GapError::new(ErrorCode::ValidationError, err.to_string()))?,
            None => HttpRequest::get(trimmed_url.to_owned()),
        }
        .with_timeout(timeout)
        .with_max_response_bytes(self.max_response_bytes)
        .with_max_redirects(0);

        for (name, val) in extra_headers {
            net_req = net_req.with_header_str(name, val).map_err(|_| {
                GapError::new(
                    ErrorCode::ValidationError,
                    "invalid HTTP header in System-1 request",
                )
            })?;
        }

        let client = HttpClient::with_resolver(policy, resolver)
            .with_optional_tls(tls)
            .with_timeout(timeout)
            .with_max_response_bytes(self.max_response_bytes)
            .with_max_redirects(0);

        let resp = tokio::time::timeout(timeout, client.send_pinned(&pinned, net_req))
            .await
            .map_err(|_| {
                GapError::new(
                    ErrorCode::DiscoveryDegraded,
                    "System-1 HTTP request exceeded deadline",
                )
            })?
            .map_err(map_gap_net_error)?;

        let status_code = resp.status.as_u16();
        let body = String::from_utf8(resp.body.to_vec()).map_err(|_| {
            GapError::new(
                ErrorCode::DiscoveryDegraded,
                "System-1 HTTP response body is not valid UTF-8",
            )
        })?;

        Ok(DecisionHttpResponse { status_code, body })
    }

    /// Blocking SSRF-guarded JSON `GET` executed on the dedicated `omni-s1-http` runtime.
    pub fn get_json(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        timeout: Duration,
    ) -> GapResult<DecisionHttpResponse> {
        self.dispatch_blocking(url, extra_headers, None, timeout)
    }

    fn dispatch_blocking(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        json_body: Option<&str>,
        timeout: Duration,
    ) -> GapResult<DecisionHttpResponse> {
        let client = self.clone();
        let url_owned = url.to_owned();
        let headers_owned: Vec<(String, String)> = extra_headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let body_owned = json_body.map(str::to_owned);

        let Some(rt) = self.io_rt.0.as_ref() else {
            return Err(GapError::new(
                ErrorCode::DiscoveryDegraded,
                "System-1 HTTP runtime already shut down",
            ));
        };
        let (tx, rx) = mpsc::sync_channel(1);
        rt.spawn(async move {
            let borrowed: Vec<(&str, &str)> = headers_owned
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let res = match body_owned {
                Some(body) => {
                    client
                        .post_json_async(&url_owned, &borrowed, &body, timeout)
                        .await
                }
                None => client.get_json_async(&url_owned, &borrowed, timeout).await,
            };
            let _ = tx.send(res);
        });

        let wait_timeout = timeout.saturating_add(Duration::from_millis(50));
        let receive = || match rx.recv_timeout(wait_timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(GapError::new(
                ErrorCode::DiscoveryDegraded,
                "System-1 HTTP transport timed out awaiting response",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(GapError::new(
                ErrorCode::DiscoveryDegraded,
                "System-1 HTTP worker terminated unexpectedly",
            )),
        };

        match Handle::try_current() {
            Ok(handle) if matches!(handle.runtime_flavor(), RuntimeFlavor::MultiThread) => {
                tokio::task::block_in_place(receive)
            }
            _ => receive(),
        }
    }
}

fn map_gap_net_error(err: GapNetError) -> GapError {
    match err {
        GapNetError::Timeout(_) => {
            GapError::new(ErrorCode::DiscoveryDegraded, "System-1 HTTP request timed out")
        }
        GapNetError::Connect(_) | GapNetError::TlsHandshake(_) => {
            GapError::new(ErrorCode::DiscoveryDegraded, "System-1 HTTP connection failed")
        }
        GapNetError::Egress(e) => GapError::new(
            ErrorCode::DiscoveryDegraded,
            format!("System-1 egress denied: {e}"),
        ),
        GapNetError::RedirectDenied { status } => GapError::new(
            ErrorCode::DiscoveryDegraded,
            format!("System-1 HTTP redirect ({status}) denied"),
        ),
        GapNetError::BodyTooLarge { max_bytes } => GapError::new(
            ErrorCode::DiscoveryDegraded,
            format!("System-1 HTTP response exceeds {max_bytes} byte cap"),
        ),
        other => GapError::new(
            ErrorCode::DiscoveryDegraded,
            format!("System-1 HTTP transport error: {other}"),
        ),
    }
}

impl DecisionHttpTransport for ReqwestDecisionTransport {
    fn post_json(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        json_body: &str,
        timeout: Duration,
    ) -> GapResult<DecisionHttpResponse> {
        self.dispatch_blocking(url, extra_headers, Some(json_body), timeout)
    }
}

/// Process-wide shared [`ReqwestDecisionTransport`] so repeated System-1 reloads/probes reuse
/// the single `omni-s1-http` I/O worker instead of spawning extra Tokio runtimes.
pub fn shared_s1_http_transport() -> GapResult<Arc<ReqwestDecisionTransport>> {
    static SHARED: OnceLock<Result<Arc<ReqwestDecisionTransport>, String>> = OnceLock::new();
    match SHARED.get_or_init(|| {
        ReqwestDecisionTransport::new()
            .map(Arc::new)
            .map_err(|e| e.to_string())
    }) {
        Ok(t) => Ok(Arc::clone(t)),
        Err(msg) => Err(GapError::new(ErrorCode::Internal, msg.clone())),
    }
}

/// Builds a [`ReceptronLayaConfig`] wired with [`ReqwestDecisionTransport`] and
/// `path_suffix: "/v1/systemone"` (Guardrail 9).
pub fn omni_laya_config(endpoint: impl Into<String>) -> GapResult<ReceptronLayaConfig> {
    let transport = shared_s1_http_transport()?;
    let mut cfg = ReceptronLayaConfig::loopback(endpoint);
    cfg.path_suffix = OMNI_LAYA_PATH_SUFFIX.to_owned();
    cfg.transport = transport;
    Ok(cfg)
}

/// Constructs a ready-to-use [`ReceptronLayaBackend`] using [`omni_laya_config`].
pub fn omni_laya_backend(endpoint: impl Into<String>) -> GapResult<ReceptronLayaBackend> {
    Ok(ReceptronLayaBackend::new(omni_laya_config(endpoint)?))
}

/// Supported System-1 provider backends standardized across GAP `gap-s1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemOneProviderKind {
    Auto,
    Ollama,
    Gemini,
    LayaServe,
    JevLts,
    JevCustom,
    LayaDaemon,
}

impl SystemOneProviderKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ollama => "ollama",
            Self::Gemini => "gemini",
            Self::LayaServe => "laya_serve",
            Self::JevLts => "jev_lts",
            Self::JevCustom => "jev_custom",
            Self::LayaDaemon => "laya_daemon",
        }
    }

    #[must_use]
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ollama" => Self::Ollama,
            "gemini"
            | "gemini_decision"
            | "gemini_decisions"
            | "gemini-decision-1"
            | "gemini-decision-2"
            | "gemini_decision_1"
            | "gemini_decision_2" => Self::Gemini,
            "laya_serve" | "laya-serve" | "vega" | "vega-u" | "vega_u" => Self::LayaServe,
            "jev_lts" | "jev-lts" | "jev-1.16.0" | "jev_1_16" => Self::JevLts,
            "jev" | "jev_custom" | "openjev" | "custom" => Self::JevCustom,
            "laya" | "laya_daemon" | "receptron" => Self::LayaDaemon,
            _ => Self::Auto,
        }
    }

    #[must_use]
    pub fn is_known_str(raw: &str) -> bool {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "auto"
                | "ollama"
                | "gemini"
                | "gemini_decision"
                | "gemini_decisions"
                | "gemini-decision-1"
                | "gemini-decision-2"
                | "gemini_decision_1"
                | "gemini_decision_2"
                | "laya_serve"
                | "laya-serve"
                | "vega"
                | "vega-u"
                | "vega_u"
                | "jev_lts"
                | "jev-lts"
                | "jev-1.16.0"
                | "jev_1_16"
                | "jev"
                | "jev_custom"
                | "openjev"
                | "custom"
                | "laya"
                | "laya_daemon"
                | "receptron"
        )
    }
}

/// Metadata for a `capabilities: ["decision"]` model installed on Ollama (`/api/tags`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OllamaDecisionModelInfo {
    pub name: String,
    pub family: Option<String>,
    pub size_bytes: Option<u64>,
    pub capabilities: Vec<String>,
}

/// Specification used to construct a concrete [`OmniS1Backend`] via `gap-s1`.
#[derive(Debug, Clone)]
pub struct OmniS1BackendSpec {
    pub provider: SystemOneProviderKind,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<SecretString>,
    pub timeout: Duration,
}

/// Unified multi-provider System-1 decision engine backed by `gap-s1` and `ReqwestDecisionTransport`.
#[derive(Debug, Clone)]
pub enum OmniS1Backend {
    Ollama {
        model: String,
        inner: JevBackend,
    },
    Gemini {
        model: String,
        inner: GeminiDecisionBackend,
    },
    LayaServe {
        model: String,
        inner: LayaServeBackend,
    },
    JevLts {
        model: String,
        inner: JevBackend,
    },
    JevCustom {
        model: String,
        inner: JevBackend,
    },
    LayaDaemon {
        model: String,
        inner: ReceptronLayaBackend,
    },
}

/// Normalizes an Ollama base URL by stripping trailing `/api/tags`, `/v1/systemone`, `/systemone`, or `/v1`.
#[must_use]
pub fn normalize_ollama_base_url(raw: &str) -> String {
    let mut trimmed = raw.trim().trim_end_matches('/').to_owned();
    for suffix in ["/api/tags", "/v1/systemone", "/systemone", "/systemOne", "/v1"] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            trimmed = stripped.trim_end_matches('/').to_owned();
            break;
        }
    }
    trimmed
}

/// Normalizes a provider endpoint URL to the root expected by its `gap-s1` backend.
#[must_use]
pub fn normalize_provider_endpoint(provider: SystemOneProviderKind, raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    match provider {
        SystemOneProviderKind::Ollama | SystemOneProviderKind::Auto => {
            normalize_ollama_base_url(trimmed)
        }
        SystemOneProviderKind::Gemini => trimmed
            .strip_suffix("/v1beta/decisions")
            .unwrap_or(trimmed)
            .trim_end_matches('/')
            .to_owned(),
        SystemOneProviderKind::JevCustom | SystemOneProviderKind::JevLts => {
            if trimmed.ends_with("/v1/systemone") || trimmed.ends_with("/systemone") {
                trimmed.to_owned()
            } else if trimmed.ends_with("/v1") {
                format!("{trimmed}/systemone")
            } else {
                trimmed.to_owned()
            }
        }
        SystemOneProviderKind::LayaDaemon | SystemOneProviderKind::LayaServe => {
            let without_suffix = trimmed
                .strip_suffix("/v1/systemone")
                .or_else(|| trimmed.strip_suffix("/systemone"))
                .or_else(|| trimmed.strip_suffix("/systemOne"))
                .unwrap_or(trimmed);
            without_suffix.trim_end_matches('/').to_owned()
        }
    }
}

impl OmniS1Backend {
    /// Builds an [`OmniS1Backend`] wired with [`shared_s1_http_transport`] (`EgressGuard` + DNS pinning + PQC TLS).
    pub fn from_spec(spec: &OmniS1BackendSpec) -> GapResult<Self> {
        let transport: Arc<dyn DecisionHttpTransport> = shared_s1_http_transport()?;
        Self::from_spec_with_transport(spec, transport)
    }

    /// Builds an [`OmniS1Backend`] with an explicit [`DecisionHttpTransport`] (useful for tests).
    pub fn from_spec_with_transport(
        spec: &OmniS1BackendSpec,
        transport: Arc<dyn DecisionHttpTransport>,
    ) -> GapResult<Self> {
        let timeout = spec.timeout.max(Duration::from_millis(200));
        let endpoint = normalize_provider_endpoint(spec.provider, &spec.endpoint);
        if endpoint.is_empty() {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                "System-1 endpoint URL must not be empty",
            ));
        }
        if let Some(ref key) = spec.api_key {
            crate::secrets::register_redactor_secret(key.expose_secret());
        }

        match spec.provider {
            SystemOneProviderKind::Ollama | SystemOneProviderKind::Auto => {
                let model = if spec.model.trim().is_empty() {
                    "laya:322m-multilingual-bf16".to_owned()
                } else {
                    spec.model.trim().to_owned()
                };
                let mut cfg = JevConfig::strict(endpoint, spec.api_key.clone());
                cfg.model = model.clone();
                cfg.io_timeout = timeout;
                cfg.transport = transport;
                Ok(Self::Ollama {
                    model,
                    inner: JevBackend::new(cfg),
                })
            }
            SystemOneProviderKind::Gemini => {
                let model = if spec.model.trim().is_empty() {
                    GEMINI_DECISION_2_DEFAULT_MODEL.to_owned()
                } else {
                    spec.model.trim().to_owned()
                };
                let mut cfg = GeminiDecisionConfig::strict_v2(endpoint, spec.api_key.clone());
                cfg.model = model.clone();
                cfg.io_timeout = timeout;
                cfg.transport = transport;
                Ok(Self::Gemini {
                    model,
                    inner: GeminiDecisionBackend::new(cfg),
                })
            }
            SystemOneProviderKind::LayaServe => {
                let model = if spec.model.trim().is_empty() {
                    LAYA_SERVE_DEFAULT_MODEL.to_owned()
                } else {
                    spec.model.trim().to_owned()
                };
                let mut cfg = LayaServeConfig::strict(endpoint, spec.api_key.clone())
                    .with_model(model.clone());
                cfg.io_timeout = timeout;
                cfg.transport = transport;
                Ok(Self::LayaServe {
                    model,
                    inner: LayaServeBackend::new(cfg),
                })
            }
            SystemOneProviderKind::JevLts => {
                let model = if spec.model.trim().is_empty() {
                    JEV_LTS_DEFAULT_MODEL.to_owned()
                } else {
                    spec.model.trim().to_owned()
                };
                let mut cfg = JevConfig::strict_lts(endpoint, spec.api_key.clone());
                cfg.model = model.clone();
                cfg.io_timeout = timeout;
                cfg.transport = transport;
                Ok(Self::JevLts {
                    model,
                    inner: JevBackend::new(cfg),
                })
            }
            SystemOneProviderKind::JevCustom => {
                let model = if spec.model.trim().is_empty() {
                    JEV_DEFAULT_MODEL.to_owned()
                } else {
                    spec.model.trim().to_owned()
                };
                let mut cfg = JevConfig::strict(endpoint, spec.api_key.clone());
                cfg.model = model.clone();
                cfg.io_timeout = timeout;
                cfg.transport = transport;
                Ok(Self::JevCustom {
                    model,
                    inner: JevBackend::new(cfg),
                })
            }
            SystemOneProviderKind::LayaDaemon => {
                let model = if spec.model.trim().is_empty() {
                    RECEPTON_LAYA_DEFAULT_MODEL.to_owned()
                } else {
                    spec.model.trim().to_owned()
                };
                let mut cfg = ReceptronLayaConfig::strict(endpoint);
                cfg.model = model.clone();
                cfg.path_suffix = OMNI_LAYA_PATH_SUFFIX.to_owned();
                cfg.io_timeout = timeout;
                cfg.transport = transport;
                Ok(Self::LayaDaemon {
                    model,
                    inner: ReceptronLayaBackend::new(cfg),
                })
            }
        }
    }

    #[must_use]
    pub const fn provider_kind(&self) -> SystemOneProviderKind {
        match self {
            Self::Ollama { .. } => SystemOneProviderKind::Ollama,
            Self::Gemini { .. } => SystemOneProviderKind::Gemini,
            Self::LayaServe { .. } => SystemOneProviderKind::LayaServe,
            Self::JevLts { .. } => SystemOneProviderKind::JevLts,
            Self::JevCustom { .. } => SystemOneProviderKind::JevCustom,
            Self::LayaDaemon { .. } => SystemOneProviderKind::LayaDaemon,
        }
    }

    #[must_use]
    pub const fn provider_label(&self) -> &'static str {
        match self {
            Self::Ollama { .. } => "ollama",
            Self::Gemini { .. } => "gemini",
            Self::LayaServe { .. } => "laya_serve",
            Self::JevLts { .. } => "jev_lts",
            Self::JevCustom { .. } => "jev",
            Self::LayaDaemon { .. } => "laya",
        }
    }

    #[must_use]
    pub fn model_name(&self) -> &str {
        match self {
            Self::Ollama { model, .. }
            | Self::Gemini { model, .. }
            | Self::LayaServe { model, .. }
            | Self::JevLts { model, .. }
            | Self::JevCustom { model, .. }
            | Self::LayaDaemon { model, .. } => model,
        }
    }

    /// Evaluates typed `choice`/`score`/`noul` questions through the configured `gap-s1` provider,
    /// scrubbing registered secrets from any error message (`SEC-041`).
    pub fn evaluate_questions(
        &self,
        state_json_or_text: &str,
        questions: &BTreeMap<String, DecisionQuestion>,
        timeout: Duration,
    ) -> GapResult<DecisionBatchResponse> {
        let res = match self {
            Self::Ollama { inner, .. }
            | Self::JevLts { inner, .. }
            | Self::JevCustom { inner, .. } => {
                inner.evaluate_questions(state_json_or_text, questions, timeout)
            }
            Self::LayaServe { inner, .. } => {
                inner.evaluate_questions(state_json_or_text, questions, timeout)
            }
            Self::Gemini { inner, .. } => {
                inner.create_decisions(state_json_or_text, questions, timeout)
            }
            Self::LayaDaemon { inner, .. } => {
                inner.system_one(state_json_or_text, questions, timeout)
            }
        };
        res.map_err(|err| {
            GapError::new(
                err.code(),
                crate::secrets::redact_secret_text(err.message()),
            )
        })
    }

    /// Executes a minimal live single-pass decision probe and returns latency in milliseconds.
    pub fn probe_live(&self, timeout: Duration) -> GapResult<u64> {
        let mut questions = BTreeMap::new();
        questions.insert(
            "ping".to_owned(),
            DecisionQuestion::Choice {
                instructions: "Select action".to_owned(),
                criteria: vec![
                    ("play".to_owned(), "Play music".to_owned()),
                    ("pause".to_owned(), "Pause playback".to_owned()),
                ],
            },
        );
        let started = Instant::now();
        let _ = self.evaluate_questions("Play music", &questions, timeout)?;
        Ok(started.elapsed().as_millis() as u64)
    }
}

impl DecisionBackend for OmniS1Backend {
    fn model_id(&self) -> &str {
        match self {
            Self::Ollama { inner, .. }
            | Self::JevLts { inner, .. }
            | Self::JevCustom { inner, .. } => DecisionBackend::model_id(inner),
            Self::Gemini { inner, .. } => DecisionBackend::model_id(inner),
            Self::LayaServe { inner, .. } => DecisionBackend::model_id(inner),
            Self::LayaDaemon { inner, .. } => DecisionBackend::model_id(inner),
        }
    }

    fn head_max_len(&self) -> usize {
        match self {
            Self::Ollama { inner, .. }
            | Self::JevLts { inner, .. }
            | Self::JevCustom { inner, .. } => inner.head_max_len(),
            Self::Gemini { inner, .. } => inner.head_max_len(),
            Self::LayaServe { inner, .. } => inner.head_max_len(),
            Self::LayaDaemon { inner, .. } => inner.head_max_len(),
        }
    }

    fn score_choice<'a>(
        &'a self,
        state_jcs: &'a str,
        question: &'a str,
        options: &'a [GroupOption],
    ) -> BoxFuture<'a, GapResult<Vec<f32>>> {
        match self {
            Self::Ollama { inner, .. }
            | Self::JevLts { inner, .. }
            | Self::JevCustom { inner, .. } => inner.score_choice(state_jcs, question, options),
            Self::Gemini { inner, .. } => inner.score_choice(state_jcs, question, options),
            Self::LayaServe { inner, .. } => inner.score_choice(state_jcs, question, options),
            Self::LayaDaemon { inner, .. } => inner.score_choice(state_jcs, question, options),
        }
    }

    fn score_choice_with_timeout<'a>(
        &'a self,
        state_jcs: &'a str,
        question: &'a str,
        options: &'a [GroupOption],
        timeout: Duration,
    ) -> BoxFuture<'a, GapResult<Vec<f32>>> {
        match self {
            Self::Ollama { inner, .. }
            | Self::JevLts { inner, .. }
            | Self::JevCustom { inner, .. } => {
                inner.score_choice_with_timeout(state_jcs, question, options, timeout)
            }
            Self::Gemini { inner, .. } => {
                inner.score_choice_with_timeout(state_jcs, question, options, timeout)
            }
            Self::LayaServe { inner, .. } => {
                inner.score_choice_with_timeout(state_jcs, question, options, timeout)
            }
            Self::LayaDaemon { inner, .. } => {
                inner.score_choice_with_timeout(state_jcs, question, options, timeout)
            }
        }
    }
}

impl MultiHeadDecisionBackend for OmniS1Backend {
    fn model_id(&self) -> &str {
        self.model_name()
    }

    fn evaluate_batch(
        &self,
        state_jcs: &str,
        questions: &BTreeMap<String, DecisionQuestion>,
        timeout: Duration,
    ) -> GapResult<DecisionBatchResponse> {
        self.evaluate_questions(state_jcs, questions, timeout)
    }
}

/// Live-swappable `GQL-025` [`DecisionEvaluationService`] wrapping `gap_server::wiring_s1::S1DecisionService`
/// over [`OmniS1Backend`] (all 7 `SystemOneProviderKind` variants) or a fallback raw [`DecisionBackend`],
/// degrading cleanly with `output_tokens == 0` when System-1 is disabled or offline (`INV-17`).
#[derive(Clone)]
pub struct OmniDecisionService {
    typed_backend: Arc<RwLock<Option<Arc<OmniS1Backend>>>>,
    raw_backend: Arc<RwLock<Option<Arc<dyn DecisionBackend>>>>,
    handles: Arc<RwLock<Option<Weak<crate::connectors::OmniRuntimeHandles>>>>,
    redactor: Arc<gap_sec::vault::Redactor>,
    timeout: Duration,
}

impl fmt::Debug for OmniDecisionService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniDecisionService")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl OmniDecisionService {
    /// Creates a live [`OmniDecisionService`] backed by the engine's shared S1 backend slots.
    #[must_use]
    pub fn new(
        typed_backend: Arc<RwLock<Option<Arc<OmniS1Backend>>>>,
        raw_backend: Arc<RwLock<Option<Arc<dyn DecisionBackend>>>>,
        handles: Arc<RwLock<Option<Weak<crate::connectors::OmniRuntimeHandles>>>>,
        redactor: Arc<gap_sec::vault::Redactor>,
        timeout: Duration,
    ) -> Self {
        Self {
            typed_backend,
            raw_backend,
            handles,
            redactor,
            timeout: timeout.max(Duration::from_millis(200)),
        }
    }

    fn scrub_warning(&self, msg: &str) -> String {
        let first = self.redactor.redact_error_message(msg);
        crate::secrets::redact_secret_text(&first)
    }

    fn active_typed_backend(&self) -> Option<Arc<OmniS1Backend>> {
        if let Ok(guard) = self.typed_backend.read() {
            if let Some(ref be) = *guard {
                return Some(Arc::clone(be));
            }
        }
        let handles_opt = self
            .handles
            .read()
            .ok()
            .and_then(|g| g.as_ref().and_then(Weak::upgrade));
        handles_opt
            .and_then(|h| crate::app_settings::get_or_init_active_s1_backend(&h.app_data_dir()))
    }

    fn degraded_batch(&self, model: &str, router: &str, reason: &str) -> DecisionBatchView {
        DecisionBatchView {
            status: DecisionStatus::Degraded,
            model: model.to_owned(),
            router: router.to_owned(),
            input_tokens: 0,
            output_tokens: 0,
            answers: Vec::new(),
            warning: Some(self.scrub_warning(reason)),
        }
    }

    async fn evaluate_with_raw_backend(
        &self,
        raw: Arc<dyn DecisionBackend>,
        req: &DecideBatchRequest,
    ) -> DecisionBatchView {
        let model = raw.model_id().to_owned();
        let router = format!("s1:{model}");
        let mut answers = Vec::with_capacity(req.questions.len());

        for q in &req.questions {
            let options: Vec<GroupOption> = match q.kind {
                DecisionQuestionKind::Choice => q
                    .criteria
                    .iter()
                    .map(|c| GroupOption {
                        key: c.key.clone(),
                        text: c.description.clone(),
                        prior: 0.0,
                    })
                    .collect(),
                DecisionQuestionKind::Score => q
                    .criteria
                    .iter()
                    .enumerate()
                    .map(|(idx, c)| GroupOption {
                        key: (idx + 1).to_string(),
                        text: c.description.clone(),
                        prior: 0.0,
                    })
                    .collect(),
                DecisionQuestionKind::Noul => {
                    let true_text = q
                        .criteria
                        .iter()
                        .find(|c| c.key == "true")
                        .map_or_else(|| "Yes / True".to_owned(), |c| c.description.clone());
                    let false_text = q
                        .criteria
                        .iter()
                        .find(|c| c.key == "false")
                        .map_or_else(|| "No / False".to_owned(), |c| c.description.clone());
                    vec![
                        GroupOption {
                            key: "yes".to_owned(),
                            text: true_text,
                            prior: 0.0,
                        },
                        GroupOption {
                            key: "no".to_owned(),
                            text: false_text,
                            prior: 0.0,
                        },
                    ]
                }
            };

            let logits = match raw
                .score_choice_with_timeout(&req.state_jcs, &q.instructions, &options, self.timeout)
                .await
            {
                Ok(l) => l,
                Err(err) => return self.degraded_batch(&model, &router, err.message()),
            };
            if logits.len() != options.len() || logits.is_empty() {
                return self.degraded_batch(
                    &model,
                    &router,
                    "S1 decision backend returned mismatched logits length",
                );
            }

            let probs = softmax_logits(&logits);
            match q.kind {
                DecisionQuestionKind::Choice => {
                    let (best_idx, &best_p) = probs
                        .iter()
                        .enumerate()
                        .max_by(|(_, a), (_, b)| a.total_cmp(b))
                        .unwrap_or((0, &0.0));
                    let prob_views = options
                        .iter()
                        .zip(probs.iter())
                        .map(|(o, &p)| DecisionProbabilityView {
                            key: o.key.clone(),
                            probability: p,
                        })
                        .collect();
                    answers.push(DecisionAnswerView {
                        key: q.key.clone(),
                        kind: DecisionQuestionKind::Choice,
                        choice: Some(options[best_idx].key.clone()),
                        score: None,
                        noul: None,
                        yes: None,
                        confidence: best_p,
                        probabilities: prob_views,
                    });
                }
                DecisionQuestionKind::Score => {
                    let mut expected = 0.0_f32;
                    let mut best_p = 0.0_f32;
                    let mut prob_views = Vec::with_capacity(options.len());
                    for (idx, &p) in probs.iter().enumerate() {
                        expected += ((idx + 1) as f32) * p;
                        if p > best_p {
                            best_p = p;
                        }
                        let key = q
                            .criteria
                            .get(idx)
                            .map_or_else(|| (idx + 1).to_string(), |c| c.key.clone());
                        prob_views.push(DecisionProbabilityView {
                            key,
                            probability: p,
                        });
                    }
                    answers.push(DecisionAnswerView {
                        key: q.key.clone(),
                        kind: DecisionQuestionKind::Score,
                        choice: None,
                        score: Some(expected),
                        noul: None,
                        yes: None,
                        confidence: best_p,
                        probabilities: prob_views,
                    });
                }
                DecisionQuestionKind::Noul => {
                    let p_true = probs.first().copied().unwrap_or(0.5).clamp(0.0, 1.0);
                    let conf = p_true.max(1.0 - p_true);
                    answers.push(DecisionAnswerView {
                        key: q.key.clone(),
                        kind: DecisionQuestionKind::Noul,
                        choice: None,
                        score: None,
                        noul: Some(p_true),
                        yes: Some(p_true >= 0.5),
                        confidence: conf,
                        probabilities: vec![
                            DecisionProbabilityView {
                                key: "yes".to_owned(),
                                probability: p_true,
                            },
                            DecisionProbabilityView {
                                key: "no".to_owned(),
                                probability: (1.0 - p_true).clamp(0.0, 1.0),
                            },
                        ],
                    });
                }
            }
        }

        DecisionBatchView {
            status: DecisionStatus::Completed,
            model,
            router,
            input_tokens: 0,
            output_tokens: 0,
            answers,
            warning: None,
        }
    }
}

impl DecisionEvaluationService for OmniDecisionService {
    fn evaluate_decisions<'a>(
        &'a self,
        ctx: &'a RequestContext,
        req: DecideBatchRequest,
    ) -> BoxFuture<'a, GapResult<DecisionBatchView>> {
        Box::pin(async move {
            if let Some(be) = self.active_typed_backend() {
                let router_id = format!("s1:{}", be.model_name());
                let svc = gap_server::wiring_s1::S1DecisionService::new(be, router_id, self.timeout);
                let mut batch = svc.evaluate_decisions(ctx, req).await?;
                batch.output_tokens = 0;
                if let Some(warning) = batch.warning.take() {
                    batch.warning = Some(self.scrub_warning(&warning));
                }
                return Ok(batch);
            }
            if let Some(raw) = self.raw_backend.read().ok().and_then(|g| g.clone()) {
                return Ok(self.evaluate_with_raw_backend(raw, &req).await);
            }
            Ok(DecisionBatchView {
                status: DecisionStatus::Unavailable,
                model: "none".to_owned(),
                router: "baseline".to_owned(),
                input_tokens: 0,
                output_tokens: 0,
                answers: Vec::new(),
                warning: Some(
                    "System-1 decision router is disabled; configure [router].provider to enable Query.gap.decide (INV-17)"
                        .to_owned(),
                ),
            })
        })
    }
}

fn ollama_decision_priority(info: &OllamaDecisionModelInfo) -> (u8, u64, &str) {
    let lower = info.name.to_ascii_lowercase();
    let is_cloud = lower.ends_with(":cloud");
    let family_rank = if is_cloud {
        5
    } else if lower.starts_with("laya:") || lower == "laya" {
        0
    } else if lower.starts_with("kev:") || lower == "kev" {
        1
    } else if lower.starts_with("d3:") || lower == "d3" {
        2
    } else if lower.starts_with("tev1:") || lower == "tev1" {
        3
    } else {
        4
    };
    (
        family_rank,
        info.size_bytes.unwrap_or(u64::MAX),
        info.name.as_str(),
    )
}

/// Parses Ollama `/api/tags` JSON and extracts installed `capabilities: ["decision"]` models.
pub fn parse_ollama_tags_decision_models(raw_json: &str) -> Result<Vec<OllamaDecisionModelInfo>, String> {
    let parsed: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid Ollama /api/tags JSON: {e}"))?;
    let models = parsed
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| "Ollama /api/tags response missing `models` array".to_string())?;

    let mut out = Vec::new();
    for entry in models {
        let Some(name) = entry
            .get("name")
            .or_else(|| entry.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let caps: Vec<String> = entry
            .get("capabilities")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let lower_name = name.to_ascii_lowercase();
        let has_decision_cap = if !caps.is_empty() {
            caps.iter().any(|c| c.eq_ignore_ascii_case("decision"))
        } else {
            // Fallback for older Ollama metadata that omits `capabilities` on `/api/tags`.
            lower_name.starts_with("laya:")
                || lower_name.starts_with("kev:")
                || lower_name.starts_with("d3:")
                || lower_name.starts_with("tev1:")
                || lower_name.starts_with("jev:")
        };
        if !has_decision_cap {
            continue;
        }

        let family = entry
            .get("details")
            .and_then(|d| d.get("family"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let size_bytes = entry.get("size").and_then(Value::as_u64);
        out.push(OllamaDecisionModelInfo {
            name: name.to_owned(),
            family,
            size_bytes,
            capabilities: caps,
        });
    }

    out.sort_by(|a, b| ollama_decision_priority(a).cmp(&ollama_decision_priority(b)));
    Ok(out)
}

/// Probes an Ollama endpoint (`/api/tags`) via `ReqwestDecisionTransport` (`gap-net`, bypasses OS proxies)
/// and returns all installed `decision` models sorted by readiness priority.
pub fn discover_ollama_decision_models(
    base_url: &str,
    timeout: Duration,
) -> Result<Vec<OllamaDecisionModelInfo>, String> {
    let base = normalize_ollama_base_url(base_url);
    if base.is_empty() {
        return Err("Ollama base URL is empty".to_owned());
    }
    let transport = shared_s1_http_transport().map_err(|e| e.to_string())?;
    let url = format!("{base}/api/tags");
    let resp = transport
        .get_json(&url, &[], timeout)
        .map_err(|e| crate::secrets::redact_secret_text(e.message()))?;
    if !(200..300).contains(&resp.status_code) {
        return Err(format!("Ollama /api/tags returned HTTP {}", resp.status_code));
    }
    parse_ollama_tags_decision_models(&resp.body)
}

/// Performs an SSRF-guarded, proxy-independent HTTP `GET /health` check against a `/v1/systemone` host.
pub fn probe_http_health(endpoint: &str, timeout: Duration) -> bool {
    let trimmed = normalize_provider_endpoint(SystemOneProviderKind::LayaDaemon, endpoint);
    if trimmed.is_empty() {
        return false;
    }
    let Ok(transport) = shared_s1_http_transport() else {
        return false;
    };
    let health_url = format!("{trimmed}/health");
    if let Ok(resp) = transport.get_json(&health_url, &[], timeout) {
        if (200..300).contains(&resp.status_code) {
            return true;
        }
    }
    let v1_health = format!("{trimmed}/v1/health");
    transport
        .get_json(&v1_health, &[], timeout)
        .is_ok_and(|resp| (200..300).contains(&resp.status_code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        http::HeaderMap,
        routing::{get, post},
    };
    use serde_json::{Value, json};
    use std::net::SocketAddr;
    use std::sync::Mutex;

    #[derive(Clone)]
    struct FixedDnsResolver(Vec<SocketAddr>);

    impl DnsResolver for FixedDnsResolver {
        fn resolve(&self, _host: &str, _port: u16) -> Result<Vec<SocketAddr>, String> {
            Ok(self.0.clone())
        }
    }

    #[tokio::test]
    async fn s1_transport_blocks_dns_rebinding_to_loopback_private_and_metadata_ips() {
        let transport = ReqwestDecisionTransport::new().expect("transport");
        for target_ip in [
            "127.0.0.1:443",
            "10.0.0.1:443",
            "172.16.0.10:443",
            "192.168.1.1:443",
            "169.254.169.254:443",
            "[::1]:443",
        ] {
            let addr: SocketAddr = target_ip.parse().unwrap();
            let err = transport
                .post_json_async_with_resolver(
                    "https://rebind.example.com/v1/systemone",
                    &[],
                    r#"{"state":"{}","questions":{}}"#,
                    Duration::from_secs(2),
                    FixedDnsResolver(vec![addr]),
                )
                .await
                .expect_err("external host resolving to private/loopback/metadata IP must be denied");
            assert!(
                err.message().contains("egress") || err.message().contains("denied"),
                "unexpected error for {target_ip}: {err}"
            );
        }

        // Non-loopback cleartext HTTP must also be denied.
        let cleartext_err = transport
            .post_json_async_with_resolver(
                "http://example.com/v1/systemone",
                &[],
                "{}",
                Duration::from_secs(2),
                FixedDnsResolver(vec!["93.184.216.34:80".parse().unwrap()]),
            )
            .await
            .expect_err("non-loopback cleartext HTTP must be rejected");
        assert!(
            cleartext_err.message().contains("egress")
                || cleartext_err.message().contains("denied")
                || cleartext_err.message().contains("HTTPS"),
            "unexpected cleartext error: {cleartext_err}"
        );
    }

    #[tokio::test]
    async fn s1_transport_allows_explicit_loopback_http_without_redirects() {
        let app = Router::new().route(
            "/v1/systemone",
            post(|Json(_body): Json<Value>| async {
                Json(json!({ "answers": { "q0": { "type": "choice", "choice": "opt_0" } } }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let transport = ReqwestDecisionTransport::new().expect("transport");
        let url = format!("http://127.0.0.1:{port}/v1/systemone");
        let resp = transport
            .post_json_async(
                &url,
                &[],
                r#"{"state":"{}","questions":{}}"#,
                Duration::from_secs(3),
            )
            .await
            .expect("explicit loopback HTTP S1 request should succeed");
        assert_eq!(resp.status_code, 200);
        assert!(resp.body.contains("opt_0"));
        srv.abort();
    }

    #[test]
    fn ollama_tags_discovery_filters_decision_and_sorts_priority() {
        let payload = r#"{
          "models": [
            {"name": "llama3:latest", "size": 4000000000, "details": {"family": "llama"}, "capabilities": ["completion", "tools"]},
            {"name": "clef:27b-cloud", "size": 320, "details": {"family": ""}, "capabilities": ["decision", "vision"]},
            {"name": "d3:2b-q8_0", "size": 3223742935, "details": {"family": "qwen35"}, "capabilities": ["decision", "vision"]},
            {"name": "kev:0.8b-q8_0", "size": 812429182, "details": {"family": "qwen35"}, "capabilities": ["decision"]},
            {"name": "laya:322m-multilingual-bf16", "size": 658415141, "details": {"family": "modern-bert"}, "capabilities": ["decision"]}
          ]
        }"#;
        let found = parse_ollama_tags_decision_models(payload).expect("valid tags JSON");
        let names: Vec<&str> = found.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "laya:322m-multilingual-bf16",
                "kev:0.8b-q8_0",
                "d3:2b-q8_0",
                "clef:27b-cloud",
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unified_omni_s1_backend_routes_ollama_gemini_and_jev_protocols() {
        let captured = Arc::new(Mutex::new(Vec::<(String, Option<String>, Option<String>, Value)>::new()));
        let cap_clone = Arc::clone(&captured);

        let app = Router::new()
            .route(
                "/api/tags",
                get(|| async {
                    Json(json!({
                        "models": [
                            {"name": "laya:322m-multilingual-bf16", "size": 658415141, "details": {"family": "modern-bert"}, "capabilities": ["decision"]},
                            {"name": "gemma4:e4b", "size": 5000000000u64, "capabilities": ["completion"]}
                        ]
                    }))
                }),
            )
            .route(
                "/v1/systemone",
                post({
                    let cap = Arc::clone(&cap_clone);
                    move |headers: HeaderMap, Json(body): Json<Value>| {
                        let cap = Arc::clone(&cap);
                        async move {
                            let auth = headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            cap.lock().unwrap().push(("systemone".into(), auth, None, body));
                            Json(json!({
                                "model": "laya:322m-multilingual-bf16",
                                "answers": {
                                    "ping": {
                                        "type": "choice",
                                        "choice": "play",
                                        "probabilities": {"play": 0.92, "pause": 0.08},
                                        "confidence": 0.84
                                    },
                                    "route": {
                                        "type": "choice",
                                        "choice": "opt_0",
                                        "probabilities": {"opt_0": 0.91, "opt_1": 0.09}
                                    }
                                },
                                "usage": {"input_tokens": 12, "output_tokens": 0}
                            }))
                        }
                    }
                }),
            )
            .route(
                "/v1beta/decisions",
                post({
                    let cap = Arc::clone(&cap_clone);
                    move |headers: HeaderMap, Json(body): Json<Value>| {
                        let cap = Arc::clone(&cap);
                        async move {
                            let xkey = headers
                                .get("x-goog-api-key")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            cap.lock().unwrap().push(("gemini".into(), None, xkey, body));
                            Json(json!({
                                "model": "gemini-decision-1",
                                "answers": {
                                    "ping": {
                                        "type": "choice",
                                        "choice": "play",
                                        "probabilities": {"play": 0.99, "pause": 0.01}
                                    }
                                }
                            }))
                        }
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://127.0.0.1:{port}");
        let discovered = discover_ollama_decision_models(&base, Duration::from_secs(2))
            .expect("should discover decision model");
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].name, "laya:322m-multilingual-bf16");

        let ollama_be = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::Ollama,
            endpoint: base.clone(),
            model: "laya:322m-multilingual-bf16".to_owned(),
            api_key: None,
            timeout: Duration::from_secs(2),
        })
        .expect("ollama backend");
        assert!(ollama_be.probe_live(Duration::from_secs(2)).is_ok());

        let options = vec![
            GroupOption {
                key: "opt_0".to_owned(),
                text: "Playback".to_owned(),
                prior: 0.5,
            },
            GroupOption {
                key: "opt_1".to_owned(),
                text: "Library".to_owned(),
                prior: 0.5,
            },
        ];
        let logits = ollama_be
            .score_choice("Play music", "Route intent", &options)
            .await
            .expect("DecisionBackend::score_choice via Ollama");
        assert_eq!(logits.len(), 2);
        assert!(logits[0] > logits[1]);

        let gemini_secret = "s1-gem-unit-test-secret-001";
        let gemini_be = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::Gemini,
            endpoint: base.clone(),
            model: gap_s1::GEMINI_DECISION_1_DEFAULT_MODEL.to_owned(),
            api_key: Some(SecretString::new(gemini_secret.to_owned())),
            timeout: Duration::from_secs(2),
        })
        .expect("gemini backend");
        assert!(gemini_be.probe_live(Duration::from_secs(2)).is_ok());

        let jev_secret = "s1-jev-unit-test-secret-002";
        let jev_be = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::JevCustom,
            endpoint: base.clone(),
            model: "nvidia/decision-v1".to_owned(),
            api_key: Some(SecretString::new(jev_secret.to_owned())),
            timeout: Duration::from_secs(2),
        })
        .expect("jev backend");
        assert!(jev_be.probe_live(Duration::from_secs(2)).is_ok());

        let log = captured.lock().unwrap();
        assert_eq!(log.len(), 4);
        assert_eq!(log[0].0, "systemone");
        assert_eq!(log[0].3.get("model").and_then(Value::as_str), Some("laya:322m-multilingual-bf16"));
        assert!(log[0].3.get("state").is_some());
        assert_eq!(log[2].0, "gemini");
        assert_eq!(log[2].2.as_deref(), Some(gemini_secret));
        assert!(log[2].3.get("input").is_some());
        assert_eq!(log[3].0, "systemone");
        assert_eq!(log[3].1.as_deref(), Some("Bearer s1-jev-unit-test-secret-002"));
        assert_eq!(log[3].3.get("model").and_then(Value::as_str), Some("nvidia/decision-v1"));

        srv.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn m18_s1_providers_laya_serve_vega_jev_lts_gemini_v2_and_noul_criteria() {
        let captured =
            Arc::new(Mutex::new(Vec::<(String, Option<String>, Option<String>, Value)>::new()));
        let cap_clone = Arc::clone(&captured);

        let app = Router::new()
            .route(
                "/v1/systemone",
                post({
                    let cap = Arc::clone(&cap_clone);
                    move |headers: HeaderMap, Json(body): Json<Value>| {
                        let cap = Arc::clone(&cap);
                        async move {
                            let auth = headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            let req_model = body
                                .get("model")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            cap.lock().unwrap().push(("systemone".into(), auth, None, body));
                            if req_model == "vega" {
                                Json(json!({
                                    "model": "nandakishorm/vega-U",
                                    "routing": { "model": "vega", "repo": "nandakishorm/vega-U", "reason": "pinned" },
                                    "answers": {
                                        "n_q": {
                                            "type": "noul",
                                            "noul": 0.91,
                                            "answer_confidence": 0.91,
                                            "prediction_set": ["true"],
                                            "abstain": false,
                                            "unbound": true,
                                            "route": "auto",
                                            "abstention": "passed"
                                        }
                                    },
                                    "usage": {
                                        "input_tokens": 42,
                                        "output_tokens": 0,
                                        "truncated": true,
                                        "state_tokens_dropped": 7
                                    }
                                }))
                            } else {
                                Json(json!({
                                    "model": req_model,
                                    "answers": {
                                        "n_q": { "type": "noul", "noul": 0.88, "confidence": 0.88 }
                                    },
                                    "usage": { "input_tokens": 18, "output_tokens": 0 }
                                }))
                            }
                        }
                    }
                }),
            )
            .route(
                "/v1beta/decisions",
                post({
                    let cap = Arc::clone(&cap_clone);
                    move |headers: HeaderMap, Json(body): Json<Value>| {
                        let cap = Arc::clone(&cap);
                        async move {
                            let xkey = headers
                                .get("x-goog-api-key")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned);
                            let model = body
                                .get("model")
                                .and_then(Value::as_str)
                                .unwrap_or(GEMINI_DECISION_2_DEFAULT_MODEL)
                                .to_owned();
                            cap.lock().unwrap().push(("gemini".into(), None, xkey, body));
                            Json(json!({
                                "model": model,
                                "answers": {
                                    "n_q": { "type": "noul", "noul": 0.85, "confidence": 0.85 }
                                },
                                "usage": { "total_input_tokens": 14, "total_output_tokens": 0 }
                            }))
                        }
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://127.0.0.1:{port}");

        let mut questions = BTreeMap::new();
        questions.insert(
            "n_q".to_owned(),
            DecisionQuestion::noul_with_criteria(
                "Route to music player?",
                "User explicitly asks to play audio",
                "General informational question",
            ),
        );

        // 1. LayaServe default model
        let laya_default = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::LayaServe,
            endpoint: format!("{base}/v1/systemone"),
            model: String::new(),
            api_key: None,
            timeout: Duration::from_secs(2),
        })
        .expect("laya_serve default backend");
        assert_eq!(laya_default.provider_label(), "laya_serve");
        assert_eq!(laya_default.model_name(), LAYA_SERVE_DEFAULT_MODEL);
        let default_res = laya_default
            .evaluate_questions("Play Bohemian Rhapsody", &questions, Duration::from_secs(2))
            .expect("laya_serve default eval");
        assert_eq!(default_res.output_tokens, 0);

        // 2. LayaServe Vega-U (73K context + conformal answer_meta + routing_model)
        let vega_secret = "s1-laya-serve-canary-7788";
        let vega_be = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::LayaServe,
            endpoint: base.clone(),
            model: gap_s1::LAYA_SERVE_VEGA_MODEL.to_owned(),
            api_key: Some(SecretString::new(vega_secret.to_owned())),
            timeout: Duration::from_secs(2),
        })
        .expect("laya_serve vega backend");
        assert_eq!(vega_be.head_max_len(), gap_s1::LAYA_SERVE_VEGA_HEAD_MAX_LEN);
        let vega_res = vega_be
            .evaluate_questions("Play music", &questions, Duration::from_secs(2))
            .expect("vega eval");
        assert_eq!(vega_res.output_tokens, 0);
        assert_eq!(vega_res.routing_model.as_deref(), Some("vega"));
        assert!(vega_res.truncated);
        assert_eq!(vega_res.state_tokens_dropped, 7);
        let meta = vega_res.answer_meta.get("n_q").expect("answer_meta for n_q");
        assert_eq!(meta.abstain, Some(false));
        assert_eq!(meta.unbound, Some(true));
        assert_eq!(meta.route.as_deref(), Some("auto"));

        // 3. Jev 1.16.0 LTSafe default model + NoulWithCriteria
        let jev_lts_secret = "s1-jev-lts-canary-4455";
        let jev_lts_be = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::JevLts,
            endpoint: base.clone(),
            model: String::new(),
            api_key: Some(SecretString::new(jev_lts_secret.to_owned())),
            timeout: Duration::from_secs(2),
        })
        .expect("jev_lts backend");
        assert_eq!(jev_lts_be.provider_label(), "jev_lts");
        assert_eq!(jev_lts_be.model_name(), JEV_LTS_DEFAULT_MODEL);
        let jev_res = jev_lts_be
            .evaluate_questions("Play track", &questions, Duration::from_secs(2))
            .expect("jev_lts eval");
        assert_eq!(jev_res.model, JEV_LTS_DEFAULT_MODEL);
        assert_eq!(jev_res.output_tokens, 0);

        // 4. Gemini Decision 2 default + Gemini Decision 1 backward compatibility
        let gem_secret = "s1-gem-v2-canary-1122";
        let gem_v2 = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::Gemini,
            endpoint: base.clone(),
            model: String::new(),
            api_key: Some(SecretString::new(gem_secret.to_owned())),
            timeout: Duration::from_secs(2),
        })
        .expect("gemini v2 default backend");
        assert_eq!(gem_v2.model_name(), GEMINI_DECISION_2_DEFAULT_MODEL);
        let gem_v2_res = gem_v2
            .evaluate_questions("Play track", &questions, Duration::from_secs(2))
            .expect("gemini v2 eval");
        assert_eq!(gem_v2_res.model, "gemini-decision-2");
        assert_eq!(gem_v2_res.output_tokens, 0);

        let gem_v1 = OmniS1Backend::from_spec(&OmniS1BackendSpec {
            provider: SystemOneProviderKind::Gemini,
            endpoint: base,
            model: gap_s1::GEMINI_DECISION_1_DEFAULT_MODEL.to_owned(),
            api_key: Some(SecretString::new(gem_secret.to_owned())),
            timeout: Duration::from_secs(2),
        })
        .expect("gemini v1 explicit backend");
        let gem_v1_res = gem_v1
            .evaluate_questions("Play track", &questions, Duration::from_secs(2))
            .expect("gemini v1 eval");
        assert_eq!(gem_v1_res.model, "gemini-decision-1");
        assert_eq!(gem_v1_res.output_tokens, 0);

        let log = captured.lock().unwrap();
        assert_eq!(log.len(), 5);
        assert_eq!(
            log[1].1.as_deref(),
            Some("Bearer s1-laya-serve-canary-7788")
        );
        assert_eq!(
            log[1].3["questions"]["n_q"]["criteria"],
            json!({
                "true": "User explicitly asks to play audio",
                "false": "General informational question"
            })
        );
        assert_eq!(
            log[2].1.as_deref(),
            Some("Bearer s1-jev-lts-canary-4455")
        );
        assert_eq!(log[2].3["model"], json!("jev-1.16.0"));
        assert_eq!(log[3].2.as_deref(), Some(gem_secret));
        assert_eq!(log[3].3["model"], json!("gemini-decision-2"));
        assert_eq!(log[4].3["model"], json!("gemini-decision-1"));

        srv.abort();
    }
}
