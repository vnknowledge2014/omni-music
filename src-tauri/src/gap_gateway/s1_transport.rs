//! Async `ReqwestDecisionTransport` implementing `gap_s1::DecisionHttpTransport` (Guardrail 9).
//!
//! Uses a dedicated single-worker Tokio async I/O runtime driving async `reqwest::Client` so HTTP
//! and HTTPS calls never panic inside outer Tokio runtimes (including `current_thread` tests) and
//! never block caller Tokio worker threads.

use std::net::IpAddr;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use futures_util::StreamExt;
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_s1::{DecisionHttpResponse, DecisionHttpTransport, ReceptronLayaBackend, ReceptronLayaConfig};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Url};
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime, RuntimeFlavor};

/// Default maximum response payload read from System-1 endpoints (`4 MiB`).
pub const DEFAULT_S1_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Default path suffix configured for `@receptron/laya` HTTP System-1 servers (`/v1/systemone`).
pub const OMNI_LAYA_PATH_SUFFIX: &str = "/v1/systemone";

const METADATA_HOSTS: &[&str] = &[
    "metadata.google.internal",
    "metadata",
    "instance-data",
    "169.254.169.254",
    "100.100.100.200",
    "fd00:ec2::254",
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

/// Non-blocking async [`reqwest::Client`]-backed [`DecisionHttpTransport`] supporting HTTP & HTTPS.
#[derive(Debug, Clone)]
pub struct ReqwestDecisionTransport {
    client: Client,
    io_rt: Arc<IoRuntimeGuard>,
    max_response_bytes: usize,
}

impl ReqwestDecisionTransport {
    /// Builds a new [`ReqwestDecisionTransport`] with redirect suppression and TLS support.
    pub fn new() -> GapResult<Self> {
        Self::with_max_response_bytes(DEFAULT_S1_MAX_RESPONSE_BYTES)
    }

    /// Builds a new [`ReqwestDecisionTransport`] enforcing `max_response_bytes` cap.
    pub fn with_max_response_bytes(max_response_bytes: usize) -> GapResult<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| {
                GapError::new(
                    ErrorCode::DiscoveryDegraded,
                    format!("failed to initialize async reqwest System-1 client: {err}"),
                )
            })?;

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
            client,
            io_rt: Arc::new(IoRuntimeGuard(Some(io_rt))),
            max_response_bytes: max_response_bytes.max(1024),
        })
    }

    /// Direct async `POST` execution using async [`reqwest::Client`], suitable for `.await` callers.
    pub async fn post_json_async(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
        json_body: &str,
        timeout: Duration,
    ) -> GapResult<DecisionHttpResponse> {
        validate_s1_url(url)?;

        let mut header_map = HeaderMap::new();
        header_map.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        for (name, val) in extra_headers {
            let hdr_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                GapError::new(
                    ErrorCode::ValidationError,
                    "invalid HTTP header name in System-1 request",
                )
            })?;
            let hdr_val = HeaderValue::from_str(val).map_err(|_| {
                GapError::new(
                    ErrorCode::ValidationError,
                    "invalid HTTP header value in System-1 request",
                )
            })?;
            header_map.insert(hdr_name, hdr_val);
        }

        let body_owned = json_body.to_owned();
        let req = self
            .client
            .post(url)
            .headers(header_map)
            .timeout(timeout)
            .body(body_owned);

        let max_bytes = self.max_response_bytes;
        let fut = async move {
            let resp = req.send().await.map_err(|err| {
                if err.is_timeout() {
                    GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        "System-1 HTTP request timed out",
                    )
                } else if err.is_connect() {
                    GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        "System-1 HTTP connection failed",
                    )
                } else {
                    GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        "System-1 HTTP transport error",
                    )
                }
            })?;

            let status_code = resp.status().as_u16();
            if let Some(content_len) = resp.content_length() {
                if usize::try_from(content_len).is_ok_and(|len| len > max_bytes) {
                    return Err(GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        format!("System-1 HTTP response exceeds {max_bytes} byte cap"),
                    ));
                }
            }

            let mut buf = Vec::with_capacity(1024);
            let mut stream = resp.bytes_stream();
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res.map_err(|_| {
                    GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        "System-1 HTTP response body read failed",
                    )
                })?;
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        format!("System-1 HTTP response exceeds {max_bytes} byte cap"),
                    ));
                }
                buf.extend_from_slice(&chunk);
            }

            let body = String::from_utf8(buf).map_err(|_| {
                GapError::new(
                    ErrorCode::DiscoveryDegraded,
                    "System-1 HTTP response body is not valid UTF-8",
                )
            })?;

            Ok(DecisionHttpResponse { status_code, body })
        };

        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| {
                GapError::new(
                    ErrorCode::DiscoveryDegraded,
                    "System-1 HTTP request exceeded deadline",
                )
            })?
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
        let client = self.clone();
        let url_owned = url.to_owned();
        let headers_owned: Vec<(String, String)> = extra_headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let body_owned = json_body.to_owned();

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
            let res = client
                .post_json_async(&url_owned, &borrowed, &body_owned, timeout)
                .await;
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

fn is_blocked_ipv4(v4: std::net::Ipv4Addr) -> bool {
    v4.is_link_local() || v4 == std::net::Ipv4Addr::new(100, 100, 100, 200)
}

fn is_blocked_ipv6(v6: std::net::Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_blocked_ipv4(mapped);
    }
    // Block fe80::/10 link-local IPv6 addresses
    if (v6.segments()[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    // Block AWS IPv6 IMDS endpoint fd00:ec2::254 in any canonical/expanded spelling
    v6 == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
}

/// Validates HTTP/HTTPS scheme and rejects cloud metadata SSRF targets prior to connecting.
fn validate_s1_url(raw: &str) -> GapResult<()> {
    let parsed = Url::parse(raw.trim()).map_err(|_| {
        GapError::new(
            ErrorCode::DiscoveryDegraded,
            "invalid System-1 endpoint URL",
        )
    })?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(GapError::new(
                ErrorCode::DiscoveryDegraded,
                format!("unsupported System-1 URL scheme `{other}` (expected http/https)"),
            ));
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(GapError::new(
            ErrorCode::DiscoveryDegraded,
            "System-1 URL must not embed credentials",
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Err(GapError::new(
            ErrorCode::DiscoveryDegraded,
            "System-1 URL missing host",
        ));
    };
    let lower = host
        .trim_matches(|c| c == '[' || c == ']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if METADATA_HOSTS.contains(&lower.as_str()) {
        return Err(GapError::new(
            ErrorCode::DiscoveryDegraded,
            "System-1 endpoint host is blocked by egress guard",
        ));
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        let blocked = match ip {
            IpAddr::V4(v4) => is_blocked_ipv4(v4),
            IpAddr::V6(v6) => is_blocked_ipv6(v6),
        };
        if blocked {
            return Err(GapError::new(
                ErrorCode::DiscoveryDegraded,
                "System-1 endpoint metadata/link-local IP is blocked by egress guard",
            ));
        }
    }
    Ok(())
}

/// Builds a [`ReceptronLayaConfig`] wired with [`ReqwestDecisionTransport`] and
/// `path_suffix: "/v1/systemone"` (Guardrail 9).
pub fn omni_laya_config(endpoint: impl Into<String>) -> GapResult<ReceptronLayaConfig> {
    let transport = Arc::new(ReqwestDecisionTransport::new()?);
    let mut cfg = ReceptronLayaConfig::loopback(endpoint);
    cfg.path_suffix = OMNI_LAYA_PATH_SUFFIX.to_owned();
    cfg.transport = transport;
    Ok(cfg)
}

/// Constructs a ready-to-use [`ReceptronLayaBackend`] using [`omni_laya_config`].
pub fn omni_laya_backend(endpoint: impl Into<String>) -> GapResult<ReceptronLayaBackend> {
    Ok(ReceptronLayaBackend::new(omni_laya_config(endpoint)?))
}
