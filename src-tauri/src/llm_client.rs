//! Unified LLM client for Ollama, OpenAI, and Anthropic providers.
//!
//! Eliminates the copy-pasted provider-switching code that was spread across
//! `analyze_track`, `analyze_eq`, `agent.rs`, and `downloader.rs`.
//!
//! ## Architecture (Functional Core / Imperative Shell)
//!
//! - **Pure functions**: `LlmProvider::from_model_string`, `parse_json_from_response`
//! - **Impure shell**: `LlmClient::send_prompt`, `LlmClient::send_prompt_blocking`

use crate::error::AppError;
use serde_json::Value;

/// Supported LLM providers.
#[derive(Debug, Clone)]
pub enum LlmProvider {
    Ollama { base_url: String, api_key: String },
    OpenAi { base_url: String, api_key: String },
    Anthropic { api_key: String },
}

impl LlmProvider {
    /// Parse a model string like `"ollama/llama3"`, `"openai/gpt-4o"`, or bare `"qwen2.5:7b"`
    /// into a `(LlmProvider, model_name)` tuple. Pure function — no side effects.
    pub fn from_model_string(model: &str, api_key: &str, api_base_url: &str) -> (Self, String) {
        let trimmed_model = model.trim();
        let (provider_name, model_name) = if trimmed_model.is_empty() {
            ("ollama", "llama3".to_string())
        } else if let Some((prefix, rest)) = trimmed_model.split_once('/') {
            let p_low = prefix.trim().to_ascii_lowercase();
            match p_low.as_str() {
                "ollama" | "openai" | "anthropic" | "litellm" | "openrouter" | "groq"
                | "deepseek" | "vllm" => {
                    let clean_rest = rest.trim();
                    let m = if clean_rest.is_empty() {
                        "llama3".to_string()
                    } else {
                        clean_rest.to_string()
                    };
                    let mapped = if p_low == "ollama" || p_low == "anthropic" {
                        p_low
                    } else {
                        "openai".to_string()
                    };
                    (
                        match mapped.as_str() {
                            "openai" => "openai",
                            "anthropic" => "anthropic",
                            _ => "ollama",
                        },
                        m,
                    )
                }
                // Bare org/model identifier (e.g. `meta-llama/Llama-3.3-70B`) — preserve full ID.
                _ => ("ollama", trimmed_model.to_string()),
            }
        } else {
            ("ollama", trimmed_model.to_string())
        };

        let trimmed_base = api_base_url.trim().trim_end_matches('/');
        let ollama_cloud = is_ollama_cloud_url(trimmed_base);

        let provider = match provider_name {
            "anthropic" => LlmProvider::Anthropic {
                api_key: api_key.to_string(),
            },
            "openai" => LlmProvider::OpenAi {
                base_url: trimmed_base.to_string(),
                api_key: api_key.to_string(),
            },
            _ if ollama_cloud => LlmProvider::OpenAi {
                base_url: trimmed_base.to_string(),
                api_key: api_key.to_string(),
            },
            _ => LlmProvider::Ollama {
                base_url: if trimmed_base.is_empty() {
                    "http://127.0.0.1:11434".to_string()
                } else {
                    trimmed_base.to_string()
                },
                api_key: api_key.to_string(),
            },
        };

        (provider, model_name)
    }

    pub(crate) fn is_local(&self) -> bool {
        match self {
            LlmProvider::Ollama { base_url, .. } | LlmProvider::OpenAi { base_url, .. } => {
                is_local_endpoint(base_url)
            }
            LlmProvider::Anthropic { .. } => false,
        }
    }

    /// Refuse to send an unauthenticated request to a provider that needs a key.
    ///
    /// Both send paths used to omit the `Authorization` header whenever the key
    /// was empty and let the request go out regardless, so a Keychain read that
    /// had merely timed out came back as the provider's own
    /// `401 Unauthorized` — indistinguishable from a revoked key, and pointing
    /// at entirely the wrong fix. Failing here says which of the two it is.
    ///
    /// A local Ollama is the case this must not break: it takes no key at all.
    fn auth_error(&self) -> Option<AppError> {
        let (api_key, needs_key) = match self {
            LlmProvider::Ollama { base_url, api_key } => (api_key, !is_local_endpoint(base_url)),
            LlmProvider::OpenAi { base_url, api_key } => (api_key, !is_local_endpoint(base_url)),
            LlmProvider::Anthropic { api_key } => (api_key, true),
        };

        if !needs_key || !api_key.trim().is_empty() {
            return None;
        }

        Some(AppError::Llm(match crate::secrets::api_key_status() {
            crate::secrets::KeyStatus::Unavailable => "Chưa đọc được API key từ Keychain — máy \
                 đang quá tải hoặc Keychain chưa mở khoá. Key của bạn vẫn còn nguyên; thử lại sau \
                 giây lát."
                .to_string(),
            _ => "Chưa có API key cho mô hình chạy trên mạng. Vào Cài đặt để nhập key.".to_string(),
        }))
    }
}

fn extract_url_host(base_url: &str) -> Option<String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host_port.strip_prefix('[') {
        Some(after) => after.split(']').next().unwrap_or(after),
        None => host_port.split(':').next().unwrap_or(host_port),
    };
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Whether `base_url` targets Ollama Cloud (`ollama.com`, `api.ollama.ai`, `ollama.cloud`),
/// which speaks the OpenAI-compatible `/v1/chat/completions` API with Bearer auth.
pub fn is_ollama_cloud_url(base_url: &str) -> bool {
    let Some(host) = extract_url_host(base_url) else {
        return false;
    };
    matches!(
        host.as_str(),
        "ollama.com" | "www.ollama.com" | "api.ollama.ai" | "ollama.cloud"
    ) || host.ends_with(".ollama.com")
        || host.ends_with(".ollama.ai")
        || host.ends_with(".ollama.cloud")
}

/// Normalize a base URL into a valid OpenAI-compatible `/v1/chat/completions` endpoint,
/// preventing `/v1/v1/chat/completions` or `/api/v1/chat/completions` duplication.
pub fn normalize_openai_chat_completions_url(base_url: &str) -> String {
    let mut base = base_url.trim().trim_end_matches('/').to_string();
    if base.is_empty()
        || base == "http://localhost:11434"
        || base == "http://127.0.0.1:11434"
    {
        return "https://api.openai.com/v1/chat/completions".to_string();
    }
    if base.ends_with("/chat/completions") {
        return base;
    }
    if is_ollama_cloud_url(&base) {
        if let Some(stripped) = base.strip_suffix("/api") {
            base = stripped.trim_end_matches('/').to_string();
        }
    }
    if base.ends_with("/v1") {
        format!("{}/chat/completions", base)
    } else {
        format!("{}/v1/chat/completions", base)
    }
}

/// Whether a base URL points at this machine, where no key is expected.
///
/// Matches on the host alone: a path or query containing the word "localhost"
/// must not make a remote endpoint look local.
pub(crate) fn is_local_endpoint(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        // Empty means "the built-in local Ollama default".
        return true;
    }
    let Some(host) = extract_url_host(trimmed) else {
        // Not an absolute URL — treat as local rather than block a local setup.
        return true;
    };

    matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
}

/// HTTP client for LLM API calls.
pub struct LlmClient {
    client: reqwest::Client,
    provider: LlmProvider,
    model_name: String,
}

impl LlmClient {
    /// Create a new async LLM client.
    pub fn new(provider: LlmProvider, model_name: String) -> Self {
        match &provider {
            LlmProvider::Ollama { api_key, .. }
            | LlmProvider::OpenAi { api_key, .. }
            | LlmProvider::Anthropic { api_key } => {
                crate::secrets::register_redactor_secret(api_key);
            }
        }
        let is_local = provider.is_local();
        let mut builder = reqwest::Client::builder()
            // Matches the agent loop: a cold local model spends most of a
            // minute loading before it emits a single token.
            .timeout(std::time::Duration::from_secs(180));
        if is_local {
            builder = builder.no_proxy();
        }
        let client = builder.build().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            provider,
            model_name,
        }
    }

    /// Create a client from a model string (convenience constructor).
    pub fn from_model_string(model: &str, api_key: &str, api_base_url: &str) -> Self {
        let (provider, model_name) = LlmProvider::from_model_string(model, api_key, api_base_url);
        Self::new(provider, model_name)
    }

    /// Send a prompt to the configured LLM provider (async).
    pub async fn send_prompt(&self, prompt: &str) -> Result<String, AppError> {
        if let Some(e) = self.provider.auth_error() {
            return Err(e);
        }
        let request_builder = match &self.provider {
            LlmProvider::OpenAi { base_url, api_key } => {
                let endpoint = normalize_openai_chat_completions_url(base_url);
                let body = if is_ollama_cloud_url(base_url) {
                    serde_json::json!({
                        "model": self.model_name,
                        "messages": [{ "role": "user", "content": prompt }],
                        "stream": false
                    })
                } else {
                    serde_json::json!({
                        "model": self.model_name,
                        "response_format": { "type": "json_object" },
                        "messages": [{ "role": "user", "content": prompt }]
                    })
                };
                let mut req = self.client.post(&endpoint).json(&body);
                if !api_key.trim().is_empty() {
                    req = req.bearer_auth(api_key.trim());
                }
                req
            }
            LlmProvider::Anthropic { api_key } => {
                let body = serde_json::json!({
                    "model": self.model_name,
                    "max_tokens": 1024,
                    "messages": [{ "role": "user", "content": prompt }]
                });
                self.client
                    .post("https://api.anthropic.com/v1/messages")
                    .header("x-api-key", api_key)
                    .header("anthropic-version", "2023-06-01")
                    .header("content-type", "application/json")
                    .json(&body)
            }
            LlmProvider::Ollama { base_url, api_key } => {
                let endpoint = format!("{}/api/generate", base_url);
                let body = serde_json::json!({
                    "model": self.model_name,
                    "prompt": prompt,
                    "format": "json",
                    "stream": false
                });
                let mut req = self.client.post(&endpoint).json(&body);
                if !api_key.is_empty() {
                    req = req.bearer_auth(api_key);
                }
                req
            }
        };

        let res = request_builder
            .send()
            .await
            .map_err(|e| AppError::Llm(crate::secrets::redact_secret_text(&format!("Connection error: {}", e))))?;

        let status = res.status();
        if !status.is_success() {
            let error_text = res.text().await.unwrap_or_default();
            return Err(AppError::Llm(crate::secrets::redact_secret_text(&format!(
                "API error ({}): {}",
                status, error_text
            ))));
        }

        let raw_text = res
            .text()
            .await
            .map_err(|e| AppError::Llm(crate::secrets::redact_secret_text(&format!("Response read error: {}", e))))?;

        let (_json_res, response_text) = parse_response_body(&raw_text)?;

        if response_text.is_empty() {
            return Err(AppError::Llm("Empty response from AI".to_string()));
        }

        Ok(response_text)
    }

    /// Send a prompt to the configured LLM provider (blocking).
    /// Used by `downloader.rs` which runs on a blocking thread.
    pub fn send_prompt_blocking(&self, prompt: &str) -> Result<String, AppError> {
        if let Some(e) = self.provider.auth_error() {
            return Err(e);
        }
        let mut builder = reqwest::blocking::Client::builder()
            // Runs on a blocking worker during downloads, so it stays tighter
            // than the interactive path — but 30 s was below the cold-start
            // time of every local model on this machine.
            .timeout(std::time::Duration::from_secs(120));
        if self.provider.is_local() {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|e| AppError::Llm(format!("Failed to build blocking client: {}", e)))?;

        let request_builder = match &self.provider {
            LlmProvider::OpenAi { base_url, api_key } => {
                let endpoint = normalize_openai_chat_completions_url(base_url);
                let body = if is_ollama_cloud_url(base_url) {
                    serde_json::json!({
                        "model": self.model_name,
                        "messages": [{ "role": "user", "content": prompt }],
                        "stream": false
                    })
                } else {
                    serde_json::json!({
                        "model": self.model_name,
                        "response_format": { "type": "json_object" },
                        "messages": [{ "role": "user", "content": prompt }]
                    })
                };
                let mut req = client.post(&endpoint).json(&body);
                if !api_key.trim().is_empty() {
                    req = req.bearer_auth(api_key.trim());
                }
                req
            }
            LlmProvider::Anthropic { api_key } => {
                let body = serde_json::json!({
                    "model": self.model_name,
                    "max_tokens": 1024,
                    "messages": [{ "role": "user", "content": prompt }]
                });
                client
                    .post("https://api.anthropic.com/v1/messages")
                    .header("x-api-key", api_key)
                    .header("anthropic-version", "2023-06-01")
                    .header("content-type", "application/json")
                    .json(&body)
            }
            LlmProvider::Ollama { base_url, api_key } => {
                let endpoint = format!("{}/api/generate", base_url);
                let body = serde_json::json!({
                    "model": self.model_name,
                    "prompt": prompt,
                    "format": "json",
                    "stream": false,
                    "options": { "temperature": 0.1 }
                });
                let mut req = client.post(&endpoint).json(&body);
                if !api_key.is_empty() {
                    req = req.bearer_auth(api_key);
                }
                req
            }
        };

        let res = request_builder
            .send()
            .map_err(|e| AppError::Llm(crate::secrets::redact_secret_text(&format!("Connection error: {}", e))))?;

        let status = res.status();
        if !status.is_success() {
            let error_text = res.text().unwrap_or_default();
            return Err(AppError::Llm(crate::secrets::redact_secret_text(&format!(
                "API error ({}): {}",
                status, error_text
            ))));
        }

        let raw_text = res
            .text()
            .map_err(|e| AppError::Llm(crate::secrets::redact_secret_text(&format!("Response read error: {}", e))))?;

        let (_json_res, response_text) = parse_response_body(&raw_text)?;

        if response_text.is_empty() {
            return Err(AppError::Llm("Empty response from AI".to_string()));
        }

        Ok(response_text)
    }
}

/// Extract the first `{...}` JSON block from an AI response string.
/// Tolerates markdown fences (`\`\`\`json ... \`\`\``).
///
/// This is a **pure function** — no side effects.
pub fn parse_json_from_response(raw: &str) -> Result<Value, AppError> {
    let trimmed = raw.trim();

    // Strip markdown fences if present
    let cleaned = trimmed
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    // Find the first { and last }
    let start = cleaned
        .find('{')
        .ok_or_else(|| AppError::Llm("No JSON object found in AI response".to_string()))?;
    let end = cleaned
        .rfind('}')
        .ok_or_else(|| AppError::Llm("No closing brace in AI response".to_string()))?;

    if end < start {
        return Err(AppError::Llm("Malformed JSON in AI response".to_string()));
    }

    let json_str = &cleaned[start..=end];
    serde_json::from_str(json_str)
        .map_err(|e| AppError::Llm(format!("Invalid JSON in AI response: {}", e)))
}

/// Parse a raw HTTP response body that may be either:
///   - Normal JSON: `{"choices": [...], ...}`
///   - SSE streaming: `data: {"choices":[{"delta":{"content":"..."}}]}\ndata: ...\ndata: [DONE]`
///
/// Some proxy APIs (e.g. 9router) ignore `"stream": false` and always return
/// SSE format. This function detects SSE, concatenates all `delta.content`
/// chunks, and returns a synthetic non-streaming OpenAI response Value.
pub fn parse_response_body(raw: &str) -> Result<(Value, String), AppError> {
    let trimmed = raw.trim();

    // ── SSE streaming format ──
    if trimmed.starts_with("data: ") {
        let mut full_content = String::new();
        let mut model = String::new();

        for line in trimmed.lines() {
            let line = line.trim();
            if line.is_empty() || line == "data: [DONE]" {
                continue;
            }
            if let Some(json_str) = line.strip_prefix("data: ") {
                if let Ok(chunk) = serde_json::from_str::<Value>(json_str) {
                    // Extract delta content
                    if let Some(delta_content) = chunk
                        .get("choices")
                        .and_then(|c| c.get(0))
                        .and_then(|c| c.get("delta"))
                        .and_then(|d| d.get("content"))
                        .and_then(|c| c.as_str())
                    {
                        full_content.push_str(delta_content);
                    }
                    // Capture model name from first chunk
                    if model.is_empty() {
                        if let Some(m) = chunk.get("model").and_then(|m| m.as_str()) {
                            model = m.to_string();
                        }
                    }
                }
            }
        }

        // Build a synthetic non-streaming response
        let synthetic = serde_json::json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": full_content
                },
                "finish_reason": "stop"
            }],
            "model": model
        });

        return Ok((synthetic, full_content));
    }

    // ── Normal JSON ──
    let json_res: Value = serde_json::from_str(trimmed).map_err(|e| {
        AppError::Llm(crate::secrets::redact_secret_text(&format!(
            "JSON parse error: {} — body: {}",
            e,
            trimmed.chars().take(200).collect::<String>()
        )))
    })?;

    // Extract content based on response structure
    let content = json_res
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .or_else(|| {
            // Ollama format
            json_res.get("response").and_then(|r| r.as_str())
        })
        .or_else(|| {
            // Ollama chat format
            json_res
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
        })
        .or_else(|| {
            // Anthropic format
            json_res
                .get("content")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("text"))
                .and_then(|t| t.as_str())
        })
        .unwrap_or("")
        .to_string();

    Ok((json_res, content))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local Ollama needs no key; blocking it would break the default setup.
    #[test]
    fn test_local_endpoints_need_no_key() {
        for local in [
            "",
            "   ",
            "http://localhost:11434",
            "http://127.0.0.1:11434",
            "http://[::1]:11434",
            "https://localhost",
            "localhost:11434",
        ] {
            assert!(
                is_local_endpoint(local),
                "{:?} should count as local",
                local
            );
        }
    }

    #[test]
    fn test_remote_endpoints_require_a_key() {
        for remote in [
            "https://ollama.com",
            "https://api.openai.com",
            "http://192.168.1.188:11434",
            // The word "localhost" in a path must not make it look local.
            "https://evil.example.com/localhost",
            // Nor in userinfo.
            "https://localhost@evil.example.com",
        ] {
            assert!(
                !is_local_endpoint(remote),
                "{:?} should count as remote",
                remote
            );
        }
    }

    #[test]
    fn test_remote_provider_without_key_fails_before_sending() {
        let provider = LlmProvider::Ollama {
            base_url: "https://ollama.com".to_string(),
            api_key: String::new(),
        };
        assert!(
            provider.auth_error().is_some(),
            "an unauthenticated request to a remote provider must not go out"
        );
    }

    #[test]
    fn test_remote_provider_with_key_is_allowed() {
        let provider = LlmProvider::Ollama {
            base_url: "https://ollama.com".to_string(),
            api_key: "sk-test".to_string(),
        };
        assert!(provider.auth_error().is_none());
    }

    #[test]
    fn test_local_provider_without_key_is_allowed() {
        let provider = LlmProvider::Ollama {
            base_url: "http://localhost:11434".to_string(),
            api_key: String::new(),
        };
        assert!(
            provider.auth_error().is_none(),
            "a local model takes no key and must stay usable"
        );
    }

    #[test]
    fn test_anthropic_always_requires_a_key() {
        let provider = LlmProvider::Anthropic {
            api_key: String::new(),
        };
        assert!(provider.auth_error().is_some());
    }

    #[test]
    fn test_bare_model_and_ollama_cloud_routing() {
        let (prov1, m1) = LlmProvider::from_model_string("qwen2.5:7b", "", "");
        assert_eq!(m1, "qwen2.5:7b");
        assert!(matches!(
            prov1,
            LlmProvider::Ollama { ref base_url, .. } if base_url == "http://127.0.0.1:11434"
        ));

        let (prov2, m2) = LlmProvider::from_model_string(
            "ollama/kimi-k2.5:cloud",
            "sk-ollama",
            "https://ollama.com/api",
        );
        assert_eq!(m2, "kimi-k2.5:cloud");
        assert!(matches!(prov2, LlmProvider::OpenAi { .. }));
        assert_eq!(
            normalize_openai_chat_completions_url("https://ollama.com/api"),
            "https://ollama.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_openai_chat_completions_url("https://ollama.com/v1"),
            "https://ollama.com/v1/chat/completions"
        );
        assert!(!is_ollama_cloud_url("https://evil.example.com/ollama.com"));
    }

    #[test]
    fn test_llm_error_redaction_scrubs_registered_api_key() {
        let synthetic_key = "sk-omni-llm-secret-unit-test-987654";
        crate::secrets::register_redactor_secret(synthetic_key);
        let raw_err = format!("upstream 401 unauthorized: Bearer {synthetic_key} rejected");
        let redacted = crate::secrets::redact_secret_text(&raw_err);
        assert!(
            !redacted.contains(synthetic_key),
            "API key must be scrubbed from upstream error messages: {redacted}"
        );
    }
}
