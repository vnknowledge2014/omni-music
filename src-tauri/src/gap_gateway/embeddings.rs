//! M13 Universal Embeddings integration over `gap_models` and `gap_net::GapNetHttpTransport`
//! (`RTE-007`..`009`, `ING-039`, `INV-17`).
//!
//! Configured strictly via optional environment variables:
//! - `OMNI_GAP_EMBEDDING_PROVIDER`: `"ollama"` | `"openai"` / `"openai_compatible"` | `"gemini"` | `"cohere"` | `"local_bert"`
//! - `OMNI_GAP_EMBEDDING_MODEL`: model preset or custom model identifier (defaults to dir name for `local_bert`)
//! - `OMNI_GAP_EMBEDDING_MODEL_DIR`: local directory containing `model.safetensors` and `tokenizer.json` for `local_bert`
//! - `OMNI_GAP_EMBEDDING_ENDPOINT`: optional base endpoint URL
//! - `OMNI_GAP_EMBEDDING_API_KEY`: optional bearer / `x-goog-api-key` credential
//! - `OMNI_GAP_EMBEDDING_DIM`: optional explicit vector dimension for custom models
//!
//! When `OMNI_GAP_EMBEDDING_PROVIDER` / `OMNI_GAP_EMBEDDING_MODEL` are unset (the default),
//! [`build_env_embedder`] returns `Ok(None)` — performing zero network calls and leaving discovery on
//! deterministic `MultilingualElementSearch` BM25.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gap_core::ids::TenantId;
use gap_core::net::{OutboundHttpError, OutboundHttpRequest, OutboundHttpTransport};
use gap_core::snapshot::{BranchDescriptor, OperationDescriptor, Snapshot};
use gap_core::traits::{BoxFuture, Embedder};
use gap_models::{
    BertEmbedderConfig, BertSafetensorsEmbedder, CachedResilientEmbedder, CohereEmbedder,
    EmbeddingAuth, EmbeddingHttpRequest, EmbeddingHttpResponse, EmbeddingHttpTransport,
    EmbeddingTransportError, EndpointLocality, GeminiEmbedder, HttpEmbedderConfig,
    OllamaNativeEmbedder, OpenAiCompatEmbedder, PresetPooling, ResilientEmbedderConfig,
    resolve_model_profile,
};
use gap_net::{GapNetHttpTransport, HttpClient, PqcTlsMode, TlsClientConfig};
use gap_sec::egress::{
    DnsResolver, EgressGuard, EgressPolicy, PinnedEndpoint, Scheme, StdDnsResolver,
    classify_blocked_ip, parse_target_url,
};
use gap_sec::vault::{Redactor, SecretString};
use gap_snapshot::{BoundedElementIndex, ElementIndexBuildConfig};

use crate::gap_gateway::s1_transport::resolve_system_ca_bundle_pem;

/// Supported M13 embedding provider dialects (HTTP + offline local SafeTensors BERT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmniEmbeddingProvider {
    Ollama,
    OpenAiCompatible,
    Gemini,
    Cohere,
    LocalBert,
}

impl OmniEmbeddingProvider {
    /// Parses a provider string case-insensitively (`ollama`, `openai`, `openai_compatible`, `gemini`, `cohere`, `local_bert`).
    pub fn parse(raw: &str) -> Result<Option<Self>, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "disabled" | "none" | "off" => Ok(None),
            "ollama" => Ok(Some(Self::Ollama)),
            "openai" | "openai_compatible" | "openai-compatible" | "litellm" | "vllm" => {
                Ok(Some(Self::OpenAiCompatible))
            }
            "gemini" | "google" => Ok(Some(Self::Gemini)),
            "cohere" => Ok(Some(Self::Cohere)),
            "local_bert" | "local-bert" | "safetensors" | "local" => Ok(Some(Self::LocalBert)),
            other => Err(format!("unsupported OMNI_GAP_EMBEDDING_PROVIDER `{other}`")),
        }
    }

    #[must_use]
    pub const fn default_endpoint(self) -> &'static str {
        match self {
            Self::Ollama => "http://127.0.0.1:11434",
            Self::OpenAiCompatible => "https://api.openai.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com",
            Self::Cohere => "https://api.cohere.com",
            Self::LocalBert => "",
        }
    }
}

/// Optional env-driven configuration for M13 universal embeddings.
#[derive(Clone)]
pub struct OmniEmbeddingConfig {
    pub provider: OmniEmbeddingProvider,
    pub model: String,
    pub model_dir: Option<PathBuf>,
    pub endpoint: String,
    pub api_key: Option<String>,
    pub explicit_dimension: Option<usize>,
    pub allow_cloud_embeddings: bool,
    pub timeout: Duration,
}

impl std::fmt::Debug for OmniEmbeddingConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OmniEmbeddingConfig")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("model_dir", &self.model_dir)
            .field("endpoint", &self.endpoint)
            .field("has_api_key", &self.api_key.is_some())
            .field("explicit_dimension", &self.explicit_dimension)
            .field("allow_cloud_embeddings", &self.allow_cloud_embeddings)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl OmniEmbeddingConfig {
    /// Reads optional embedding configuration from `OMNI_GAP_EMBEDDING_*` env vars.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_env_lookup(|key| std::env::var(key).ok())
    }

    pub(crate) fn from_env_lookup<F>(mut get: F) -> Result<Option<Self>, String>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let provider_raw = get("OMNI_GAP_EMBEDDING_PROVIDER").unwrap_or_default();
        let Some(provider) = OmniEmbeddingProvider::parse(&provider_raw)? else {
            return Ok(None);
        };
        let model_dir = get("OMNI_GAP_EMBEDDING_MODEL_DIR")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let mut model = get("OMNI_GAP_EMBEDDING_MODEL")
            .unwrap_or_default()
            .trim()
            .to_owned();
        if provider == OmniEmbeddingProvider::LocalBert {
            let Some(ref dir) = model_dir else {
                return Err(
                    "OMNI_GAP_EMBEDDING_MODEL_DIR must be set when OMNI_GAP_EMBEDDING_PROVIDER=local_bert"
                        .to_owned(),
                );
            };
            if model.is_empty() {
                model = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("local-bert")
                    .to_owned();
            }
        } else if model.is_empty() {
            return Err(
                "OMNI_GAP_EMBEDDING_MODEL must be set when OMNI_GAP_EMBEDDING_PROVIDER is enabled"
                    .to_owned(),
            );
        }
        let endpoint = get("OMNI_GAP_EMBEDDING_ENDPOINT")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| provider.default_endpoint().to_owned());
        let api_key = get("OMNI_GAP_EMBEDDING_API_KEY")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let explicit_dimension = get("OMNI_GAP_EMBEDDING_DIM")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<usize>()
                    .map_err(|_| format!("invalid OMNI_GAP_EMBEDDING_DIM `{s}`"))
            })
            .transpose()?;
        let allow_cloud_embeddings = get("OMNI_GAP_EMBEDDING_ALLOW_CLOUD")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
            .unwrap_or(true);

        Ok(Some(Self {
            provider,
            model,
            model_dir,
            endpoint,
            api_key,
            explicit_dimension,
            allow_cloud_embeddings,
            timeout: Duration::from_secs(5),
        }))
    }
}

/// [`gap_models::EmbeddingHttpTransport`] backed by [`gap_net::GapNetHttpTransport`] and
/// [`gap_sec::egress::EgressGuard`].
#[derive(Debug, Clone)]
pub struct GapNetEmbeddingTransport<R: DnsResolver = StdDnsResolver> {
    guard: EgressGuard<R>,
    transport: GapNetHttpTransport<R>,
    redactor: Arc<Redactor>,
}

impl GapNetEmbeddingTransport<StdDnsResolver> {
    /// Builds a [`GapNetEmbeddingTransport`] using [`StdDnsResolver`] and [`EgressPolicy`].
    #[must_use]
    pub fn new(policy: EgressPolicy, tls: Option<TlsClientConfig>, redactor: Arc<Redactor>) -> Self {
        Self::with_resolver(policy, StdDnsResolver, tls, redactor)
    }
}

impl<R: DnsResolver + Clone + std::fmt::Debug> GapNetEmbeddingTransport<R> {
    /// Builds a [`GapNetEmbeddingTransport`] with an explicit [`DnsResolver`].
    #[must_use]
    pub fn with_resolver(
        policy: EgressPolicy,
        resolver: R,
        tls: Option<TlsClientConfig>,
        redactor: Arc<Redactor>,
    ) -> Self {
        let guard = EgressGuard::with_resolver(policy.clone(), resolver.clone());
        let client = HttpClient::with_resolver(policy, resolver)
            .with_optional_tls(tls)
            .with_max_redirects(0);
        Self {
            guard,
            transport: GapNetHttpTransport::new(client),
            redactor,
        }
    }

    fn post_json_blocking(
        &self,
        req: EmbeddingHttpRequest,
    ) -> Result<EmbeddingHttpResponse, EmbeddingTransportError> {
        let pinned = self
            .guard
            .check_and_pin(&req.url)
            .map_err(|err| EmbeddingTransportError::BlockedEgress(self.redactor.redact_error_message(&err.to_string())))?;
        let locality = classify_pinned_locality(&pinned);
        match (locality, pinned.scheme) {
            (EndpointLocality::Cloud, _) if !req.allow_cloud_embeddings => {
                return Err(EmbeddingTransportError::CloudEmbeddingsDisabled);
            }
            (EndpointLocality::Cloud, Scheme::Http) => {
                return Err(EmbeddingTransportError::CloudRequiresHttps);
            }
            _ => {}
        }

        let mut out_req = OutboundHttpRequest::post(req.url, req.body.into_bytes())
            .with_header("content-type", "application/json")
            .with_header("accept", "application/json")
            .with_timeout(req.timeout)
            .with_max_response_bytes(req.max_response_bytes)
            .with_max_redirects(0);
        for (k, v) in req.headers {
            out_req = out_req.with_header(k, v);
        }

        let resp = self
            .transport
            .send_blocking(out_req)
            .map_err(|err| map_outbound_err(err, &self.redactor))?;
        let raw_body = String::from_utf8(resp.body)
            .map_err(|_| EmbeddingTransportError::Network("non-UTF-8 embedding response".to_owned()))?;
        let body = if (200..300).contains(&resp.status) {
            raw_body
        } else {
            self.redactor.redact_error_message(&raw_body)
        };
        Ok(EmbeddingHttpResponse {
            status_code: resp.status,
            body,
            locality,
        })
    }
}

impl<R: DnsResolver + Clone + Send + Sync + std::fmt::Debug + 'static> EmbeddingHttpTransport
    for GapNetEmbeddingTransport<R>
{
    fn post_json<'a>(
        &'a self,
        req: EmbeddingHttpRequest,
    ) -> BoxFuture<'a, Result<EmbeddingHttpResponse, EmbeddingTransportError>> {
        let this = self.clone();
        Box::pin(async move {
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => handle
                    .spawn_blocking(move || this.post_json_blocking(req))
                    .await
                    .map_err(|err| {
                        EmbeddingTransportError::Network(format!(
                            "embedding worker join failed: {err}"
                        ))
                    })?,
                Err(_) => this.post_json_blocking(req),
            }
        })
    }
}

fn classify_pinned_locality(pinned: &PinnedEndpoint) -> EndpointLocality {
    if pinned.pinned_addrs.is_empty() {
        return EndpointLocality::Cloud;
    }
    for sa in &pinned.pinned_addrs {
        let ip = sa.ip();
        if classify_blocked_ip(ip).is_some() || !ip.is_loopback() {
            return EndpointLocality::Cloud;
        }
    }
    EndpointLocality::Local
}

fn map_outbound_err(err: OutboundHttpError, redactor: &Redactor) -> EmbeddingTransportError {
    match err {
        OutboundHttpError::Timeout(_) => EmbeddingTransportError::Timeout,
        OutboundHttpError::EgressDenied(msg) => {
            EmbeddingTransportError::BlockedEgress(redactor.redact_error_message(&msg))
        }
        other => EmbeddingTransportError::Network(redactor.redact_error_message(&other.to_string())),
    }
}

/// Builds a [`CachedResilientEmbedder`] from [`OmniEmbeddingConfig`] using offline local SafeTensors
/// BERT (`local_bert`) or `gap_net::GapNetHttpTransport` (HTTP providers).
pub fn build_embedder_from_config(
    cfg: &OmniEmbeddingConfig,
    redactor: Arc<Redactor>,
) -> Result<Arc<dyn Embedder>, String> {
    if cfg.provider == OmniEmbeddingProvider::LocalBert {
        let dir = cfg
            .model_dir
            .as_deref()
            .ok_or_else(|| "missing OMNI_GAP_EMBEDDING_MODEL_DIR for local_bert".to_owned())?;
        let weights_path = dir.join("model.safetensors");
        let tokenizer_path = dir.join("tokenizer.json");
        let weights = std::fs::read(&weights_path).map_err(|err| {
            format!(
                "failed to read local BERT weights `{}`: {err}",
                weights_path.display()
            )
        })?;
        let tokenizer = std::fs::read(&tokenizer_path).map_err(|err| {
            format!(
                "failed to read local BERT tokenizer `{}`: {err}",
                tokenizer_path.display()
            )
        })?;
        let bert_cfg = match resolve_model_profile(
            &cfg.model,
            cfg.explicit_dimension,
            None,
            None,
            None,
            true,
        ) {
            Ok(profile) => BertEmbedderConfig::from_profile(&profile),
            Err(_) => BertEmbedderConfig {
                model_id: cfg.model.clone(),
                query_prefix: String::new(),
                passage_prefix: String::new(),
                pooling: PresetPooling::Mean,
                truncate_dim: cfg.explicit_dimension,
                normalize_l2: true,
                max_seq_len: gap_models::DEFAULT_MAX_SEQ_LEN,
                num_heads: None,
                layer_norm_eps: gap_models::DEFAULT_LAYER_NORM_EPS,
            },
        };
        let raw: Arc<dyn Embedder> = Arc::new(
            BertSafetensorsEmbedder::from_bytes(&weights, &tokenizer, bert_cfg)
                .map_err(|err| err.message().to_owned())?,
        );
        return Ok(Arc::new(CachedResilientEmbedder::new(
            raw,
            ResilientEmbedderConfig::default(),
        )));
    }

    let parsed = parse_target_url(cfg.endpoint.trim())
        .map_err(|err| format!("invalid embedding endpoint `{}`: {err}", cfg.endpoint))?;
    let is_explicit_loopback =
        matches!(parsed.normalized_host.as_str(), "localhost" | "127.0.0.1" | "::1");
    let mut policy = if is_explicit_loopback {
        EgressPolicy::for_branch(cfg.endpoint.trim(), true, &[] as &[&str])
            .map_err(|err| format!("embedding egress policy error: {err}"))?
    } else {
        EgressPolicy::default()
    };
    policy.max_redirects = 0;
    policy.connect_timeout = cfg.timeout;

    let tls = if parsed.scheme == Scheme::Https {
        let bundle = resolve_system_ca_bundle_pem()
            .ok_or_else(|| "missing system CA bundle for HTTPS embedding provider".to_owned())?;
        Some(
            TlsClientConfig::from_pem_bundle_with_pqc(
                &bundle,
                None,
                None,
                PqcTlsMode::HybridPreferred,
            )
            .map_err(|err| format!("failed to configure embedding PQC TLS: {err}"))?,
        )
    } else {
        None
    };

    if let Some(ref key) = cfg.api_key {
        redactor.register_secret(&SecretString::from_slice(key));
    }

    let profile = resolve_model_profile(
        &cfg.model,
        cfg.explicit_dimension,
        None,
        None,
        None,
        true,
    )
    .map_err(|err| err.message().to_owned())?;

    let auth = match (&cfg.provider, &cfg.api_key) {
        (_, None) => EmbeddingAuth::None,
        (OmniEmbeddingProvider::Gemini, Some(k)) => EmbeddingAuth::x_goog_api_key(k.clone()),
        (_, Some(k)) => EmbeddingAuth::bearer(k.clone()),
    };

    let transport: Arc<dyn EmbeddingHttpTransport> =
        Arc::new(GapNetEmbeddingTransport::new(policy, tls, redactor));
    let http_cfg = HttpEmbedderConfig::new(cfg.endpoint.clone(), profile)
        .with_auth(auth)
        .with_allow_cloud_embeddings(cfg.allow_cloud_embeddings)
        .with_timeout(cfg.timeout);

    let raw: Arc<dyn Embedder> = match cfg.provider {
        OmniEmbeddingProvider::Ollama => Arc::new(
            OllamaNativeEmbedder::new(http_cfg, transport)
                .map_err(|err| err.message().to_owned())?,
        ),
        OmniEmbeddingProvider::OpenAiCompatible => Arc::new(
            OpenAiCompatEmbedder::new(http_cfg, transport)
                .map_err(|err| err.message().to_owned())?,
        ),
        OmniEmbeddingProvider::Gemini => Arc::new(
            GeminiEmbedder::new(http_cfg, transport).map_err(|err| err.message().to_owned())?,
        ),
        OmniEmbeddingProvider::Cohere => Arc::new(
            CohereEmbedder::new(http_cfg, transport).map_err(|err| err.message().to_owned())?,
        ),
        OmniEmbeddingProvider::LocalBert => {
            return Err("local_bert handled via offline SafeTensors loader".to_owned());
        }
    };

    Ok(Arc::new(CachedResilientEmbedder::new(
        raw,
        ResilientEmbedderConfig::default(),
    )))
}

/// Builds an optional env-configured M13 embedder; returns `Ok(None)` when unset.
pub fn build_env_embedder(redactor: Arc<Redactor>) -> Result<Option<Arc<dyn Embedder>>, String> {
    let Some(cfg) = OmniEmbeddingConfig::from_env()? else {
        return Ok(None);
    };
    build_embedder_from_config(&cfg, redactor).map(Some)
}

/// Precomputed dense embeddings bundle ready to pass to [`build_bounded_index_from_snapshot`].
#[derive(Debug, Clone, Default)]
pub struct PrecomputedOmniEmbeddings {
    pub embedding_model_id: Option<String>,
    pub vectors: BTreeMap<String, Vec<f32>>,
    pub degraded_warning: Option<String>,
}

fn build_passage(branch: &BranchDescriptor, op: &OperationDescriptor) -> String {
    let mut parts = vec![
        branch.id.as_str().to_owned(),
        op.id.name().to_owned(),
        branch.synopsis.clone(),
    ];
    for ex in &op.examples {
        if ex.positive && !ex.intent.trim().is_empty() {
            parts.push(ex.intent.trim().to_owned());
        }
    }
    parts
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Precomputes dense vectors keyed by `"op:<op_id>"` for [`BoundedElementIndex`], degrading
/// cleanly to BM25-only (`vectors = empty, embedding_model_id = None`) on failure, timeout, or
/// dimension mismatch (`INV-17`).
pub async fn precompute_snapshot_embeddings(
    branches: &[Arc<BranchDescriptor>],
    embedder: &dyn Embedder,
    batch_size: usize,
    redactor: &Redactor,
) -> PrecomputedOmniEmbeddings {
    let mut items: Vec<(String, String)> = branches
        .iter()
        .flat_map(|b| {
            b.operations.iter().filter_map(|op| {
                let passage = build_passage(b, op);
                (!passage.is_empty()).then(|| (format!("op:{}", op.id.as_str()), passage))
            })
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    if items.is_empty() {
        return PrecomputedOmniEmbeddings::default();
    }

    let expected_dim = embedder.dimension();
    let model_id = embedder.model_id();
    let mut vectors = BTreeMap::new();
    for chunk in items.chunks(batch_size.clamp(1, 512)) {
        let refs: Vec<&str> = chunk.iter().map(|(_, text)| text.as_str()).collect();
        match embedder.embed(&refs).await {
            Ok(batch) if batch.len() == chunk.len() => {
                for ((elem_id, _), vec) in chunk.iter().zip(batch) {
                    if vec.len() != expected_dim || vec.is_empty() || !vec.iter().all(|v| v.is_finite()) {
                        return PrecomputedOmniEmbeddings {
                            embedding_model_id: None,
                            vectors: BTreeMap::new(),
                            degraded_warning: Some(format!(
                                "GAP_DISCOVERY_DEGRADED: invalid vector from `{model_id}` (expected dim {expected_dim}, got {})",
                                vec.len()
                            )),
                        };
                    }
                    vectors.insert(elem_id.clone(), vec);
                }
            }
            Ok(batch) => {
                return PrecomputedOmniEmbeddings {
                    embedding_model_id: None,
                    vectors: BTreeMap::new(),
                    degraded_warning: Some(format!(
                        "GAP_DISCOVERY_DEGRADED: provider `{model_id}` returned {} vectors for {} items",
                        batch.len(),
                        chunk.len()
                    )),
                };
            }
            Err(err) => {
                return PrecomputedOmniEmbeddings {
                    embedding_model_id: None,
                    vectors: BTreeMap::new(),
                    degraded_warning: Some(format!(
                        "GAP_DISCOVERY_DEGRADED: {}",
                        redactor.redact_error_message(err.message())
                    )),
                };
            }
        }
    }

    PrecomputedOmniEmbeddings {
        embedding_model_id: Some(model_id.to_owned()),
        vectors,
        degraded_warning: None,
    }
}

/// Builds a [`BoundedElementIndex`] from `snapshot` branches with optional precomputed dense vectors.
pub fn build_bounded_index_from_snapshot(
    snapshot: &Snapshot,
    tenant: &TenantId,
    precomputed: Option<&PrecomputedOmniEmbeddings>,
) -> gap_core::error::GapResult<BoundedElementIndex> {
    let branches: Vec<Arc<BranchDescriptor>> = snapshot.branches.values().cloned().collect();
    let mut cfg = ElementIndexBuildConfig {
        tenant: tenant.clone(),
        ..ElementIndexBuildConfig::default()
    };
    if let Some(pre) = precomputed {
        if let Some(ref model_id) = pre.embedding_model_id {
            if !pre.vectors.is_empty() {
                cfg.index_config.embedding_model_id = Some(model_id.clone());
                return BoundedElementIndex::build_from_branches_with_embeddings(
                    &branches,
                    cfg,
                    &BTreeMap::new(),
                    Some(&pre.vectors),
                );
            }
        }
    }
    BoundedElementIndex::build_from_branches(&branches, cfg, &BTreeMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_core::error::{ErrorCode, GapError, GapResult};
    use gap_core::ids::{BranchId, BranchUid};
    use gap_core::snapshot::{BranchStatus, Endpoint, Protocol, Snapshot, TrustTier};
    use gap_core::traits::ElementSearch;
    use gap_proto::ngc::v1::{
        Capabilities as ProtoCapabilities, ConnectorDescription, Limits as ProtoLimits,
        MetaSummary, OpKind as ProtoOpKind, OperationDescriptor as ProtoOp, SideEffectHint,
    };
    use gap_snapshot::{BranchInput, SnapshotBuilder, compose};
    use std::collections::HashMap;

    #[derive(Debug)]
    struct StubEmbedder {
        model_id: String,
        dim: usize,
        fail: bool,
        wrong_dim: bool,
    }

    impl Embedder for StubEmbedder {
        fn model_id(&self) -> &str {
            &self.model_id
        }

        fn dimension(&self) -> usize {
            self.dim
        }

        fn embed<'a>(
            &'a self,
            texts: &'a [&'a str],
        ) -> BoxFuture<'a, GapResult<Vec<Vec<f32>>>> {
            let fail = self.fail;
            let wrong_dim = self.wrong_dim;
            let dim = self.dim;
            Box::pin(async move {
                if fail {
                    return Err(GapError::new(
                        ErrorCode::DiscoveryDegraded,
                        "simulated embedding timeout against sk-secret-embed-123",
                    ));
                }
                let out = texts
                    .iter()
                    .map(|t| {
                        if wrong_dim {
                            vec![1.0_f32; dim + 1]
                        } else if t.contains("betaOp") {
                            let mut v = vec![0.0_f32; dim];
                            if dim > 1 {
                                v[1] = 1.0;
                            }
                            v
                        } else {
                            let mut v = vec![0.0_f32; dim];
                            if dim > 0 {
                                v[0] = 1.0;
                            }
                            v
                        }
                    })
                    .collect();
                Ok(out)
            })
        }
    }

    fn make_branch_input(idx: u16, slug: &str, field_name: &str, synopsis: &str) -> BranchInput {
        let branch_id = BranchId::new(slug).unwrap();
        let op = ProtoOp {
            name: field_name.to_owned(),
            kind: ProtoOpKind::Query as i32,
            description: format!("Fetch {field_name}"),
            input_schema: None,
            output_schema: None,
            side_effect_hint: SideEffectHint::SeNone as i32,
            idempotent_hint: true,
            supports_dry_run: false,
            compensation_operation: String::new(),
            examples: Vec::new(),
            cost_weight: 1,
            pagination: 0,
            key_fields: Vec::new(),
            annotations: HashMap::new(),
        };
        BranchInput {
            id: branch_id,
            uid: BranchUid::from_unix_ms(1_761_900_000_000 + u64::from(idx), [idx as u8; 10]),
            protocol: Protocol::Graphql,
            trust: TrustTier::T0,
            endpoint: Endpoint {
                uri: format!("inproc://{slug}"),
                transport: "inproc".to_owned(),
            },
            description: ConnectorDescription {
                connector_id: slug.to_owned(),
                connector_version: "0.1.0".to_owned(),
                ngc_version: "gap/0.1".to_owned(),
                protocol: gap_proto::ngc::v1::Protocol::Graphql as i32,
                spec_hash: format!("{idx:064x}"),
                capabilities: Some(ProtoCapabilities::default()),
                limits: Some(ProtoLimits {
                    max_batch_size: 64,
                    max_in_flight: 32,
                    max_page_size: 200,
                    default_timeout_ms: 2_500,
                    max_response_bytes: 1_048_576,
                }),
                schema_sdl: format!("type Query {{ {field_name}: String }}"),
                operations: vec![op],
                meta: Some(MetaSummary {
                    node_categories: Vec::new(),
                    edge_predicates: Vec::new(),
                    synopsis_hint: synopsis.to_owned(),
                }),
                auth: None,
            },
            status: BranchStatus::Active,
        }
    }

    fn make_test_snapshot() -> Snapshot {
        let base = Snapshot::empty(0);
        let comp = compose(&[
            make_branch_input(1, "alpha", "alphaOp", "alpha tracks"),
            make_branch_input(2, "beta", "betaOp", "beta rooms"),
        ])
        .unwrap();
        SnapshotBuilder::new(&base, comp).build()
    }

    #[test]
    fn env_unset_defaults_to_none_and_deterministic_bm25() {
        let cfg = OmniEmbeddingConfig::from_env_lookup(|_| None).unwrap();
        assert!(cfg.is_none(), "embeddings must be opt-in when env vars are unset");

        let snap = make_test_snapshot();
        let tenant = TenantId::default_tenant();
        let idx = build_bounded_index_from_snapshot(&snap, &tenant, None).unwrap();
        assert_eq!(idx.embedding_model_id(), None);
        assert_eq!(idx.dense_vector_count(), 0);
        let hits = idx.search(&tenant.scope(), "beta rooms", None, 2).unwrap();
        assert_eq!(hits[0].element_id, "op:beta.betaOp");
    }

    #[tokio::test]
    async fn m13_dense_precompute_and_degraded_bm25_fallback() {
        let snap = make_test_snapshot();
        let branches: Vec<Arc<BranchDescriptor>> = snap.branches.values().cloned().collect();
        let tenant = TenantId::default_tenant();
        let redactor = Redactor::default();
        redactor.register_secret(&SecretString::new("sk-secret-embed-123".to_owned()));

        // Valid dense vectors populate BoundedElementIndex and rank dense query first.
        let ok_embedder = StubEmbedder {
            model_id: "stub-embed@4".to_owned(),
            dim: 4,
            fail: false,
            wrong_dim: false,
        };
        let pre = precompute_snapshot_embeddings(&branches, &ok_embedder, 16, &redactor).await;
        assert!(pre.degraded_warning.is_none(), "{:?}", pre.degraded_warning);
        assert_eq!(pre.embedding_model_id.as_deref(), Some("stub-embed@4"));
        assert_eq!(pre.vectors.len(), 2);

        let dense_idx = build_bounded_index_from_snapshot(&snap, &tenant, Some(&pre)).unwrap();
        assert_eq!(dense_idx.embedding_model_id(), Some("stub-embed@4"));
        assert_eq!(dense_idx.dense_vector_count(), 2);
        let hits = dense_idx
            .search(&tenant.scope(), "zzz_unrelated_tokens", Some(&[0.0, 1.0, 0.0, 0.0]), 2)
            .unwrap();
        assert_eq!(hits[0].element_id, "op:beta.betaOp");

        // Error or dimension mismatch degrades cleanly with GAP_DISCOVERY_DEGRADED + BM25 fallback.
        for bad in [
            StubEmbedder {
                model_id: "broken-embed@4".to_owned(),
                dim: 4,
                fail: true,
                wrong_dim: false,
            },
            StubEmbedder {
                model_id: "dim-mismatch@4".to_owned(),
                dim: 4,
                fail: false,
                wrong_dim: true,
            },
        ] {
            let degraded = precompute_snapshot_embeddings(&branches, &bad, 16, &redactor).await;
            let warn = degraded.degraded_warning.as_deref().unwrap_or_default();
            assert!(warn.contains("GAP_DISCOVERY_DEGRADED"), "{warn}");
            assert!(!warn.contains("sk-secret-embed-123"), "secret must be redacted: {warn}");
            assert!(degraded.vectors.is_empty());

            let fb_idx =
                build_bounded_index_from_snapshot(&snap, &tenant, Some(&degraded)).unwrap();
            assert_eq!(fb_idx.embedding_model_id(), None);
            let fb_hits = fb_idx.search(&tenant.scope(), "beta rooms", None, 2).unwrap();
            assert_eq!(fb_hits[0].element_id, "op:beta.betaOp");
        }
    }
}
