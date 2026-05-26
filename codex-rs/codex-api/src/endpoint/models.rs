use crate::auth::SharedAuthProvider;
use crate::endpoint::session::EndpointSession;
use crate::error::ApiError;
use crate::provider::Provider;
use codex_client::HttpTransport;
use codex_client::RequestTelemetry;
use codex_protocol::config_types::ReasoningSummary;
use codex_protocol::openai_models::ConfigShellToolType;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ModelsResponse;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::TruncationPolicyConfig;
use codex_protocol::openai_models::WebSearchToolType;
use codex_protocol::openai_models::default_input_modalities;
use http::HeaderMap;
use http::Method;
use http::header::ETAG;
use serde::Deserialize;
use std::sync::Arc;
use tracing::info;

pub struct ModelsClient<T: HttpTransport> {
    session: EndpointSession<T>,
}

impl<T: HttpTransport> ModelsClient<T> {
    pub fn new(transport: T, provider: Provider, auth: SharedAuthProvider) -> Self {
        Self {
            session: EndpointSession::new(transport, provider, auth),
        }
    }

    pub fn with_telemetry(self, request: Option<Arc<dyn RequestTelemetry>>) -> Self {
        Self {
            session: self.session.with_request_telemetry(request),
        }
    }

    fn path() -> &'static str {
        "models"
    }

    fn append_client_version_query(req: &mut codex_client::Request, client_version: &str) {
        let separator = if req.url.contains('?') { '&' } else { '?' };
        req.url = format!("{}{}client_version={client_version}", req.url, separator);
    }

    pub async fn list_models(
        &self,
        client_version: &str,
        extra_headers: HeaderMap,
    ) -> Result<(Vec<ModelInfo>, Option<String>), ApiError> {
        let resp = self
            .session
            .execute_with(
                Method::GET,
                Self::path(),
                extra_headers,
                /*body*/ None,
                |req| {
                    Self::append_client_version_query(req, client_version);
                },
            )
            .await?;

        let header_etag = extract_etag(&resp.headers);
        let body_str = String::from_utf8_lossy(&resp.body);

        info!(
            target: "codex.models_metadata",
            body = %truncate_str(&body_str, 4096),
            content_type = ?resp.headers.get(http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            "received /models response",
        );

        // Try the Codex-specific ModelsResponse format first.
        if let Ok(ModelsResponse { models }) = serde_json::from_slice::<ModelsResponse>(&resp.body)
        {
            info!(
                target: "codex.models_metadata",
                format = "codex",
                model_count = models.len(),
                slugs = ?models.iter().map(|m| &m.slug).collect::<Vec<_>>(),
                "parsed models response (Codex format)",
            );
            return Ok((models, header_etag));
        }

        // Fall back to the standard OpenAI /v1/models list shape
        // (`{"object":"list","data":[{"id":"...","object":"model",...}]}`)
        // returned by providers such as DeepSeek, custom OpenAI-compatible
        // proxies, and the public OpenAI API.
        if let Ok(list) = serde_json::from_slice::<OpenAiStandardModelsList>(&resp.body) {
            let models: Vec<ModelInfo> = list
                .data
                .into_iter()
                .map(model_info_from_standard_entry)
                .collect();
            info!(
                target: "codex.models_metadata",
                format = "openai_standard",
                model_count = models.len(),
                slugs = ?models.iter().map(|m| &m.slug).collect::<Vec<_>>(),
                "parsed models response (standard OpenAI format)",
            );
            return Ok((models, header_etag));
        }

        info!(
            target: "codex.models_metadata",
            "failed to parse /models response in any known format",
        );
        Err(ApiError::Stream(format!(
            "failed to decode models response; body: {body_str}",
        )))
    }
}

fn extract_etag(headers: &HeaderMap) -> Option<String> {
    headers
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string)
}

fn truncate_str(s: &str, max_len: usize) -> &str {
    if s.len() <= max_len { s } else { &s[..max_len] }
}

/// Standard OpenAI `/v1/models` response shape.
///
/// Used as a fallback when the Codex-specific `ModelsResponse` schema does not
/// match (non-OpenAI providers, custom proxies, etc.).
#[derive(Debug, Deserialize)]
struct OpenAiStandardModelsList {
    data: Vec<OpenAiStandardModelEntry>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStandardModelEntry {
    id: String,
}

/// Build a minimal `ModelInfo` from a standard `/v1/models` list entry.
///
/// When a provider (e.g. DeepSeek) returns model IDs without the rich
/// Codex-specific metadata, we synthesize a `ModelInfo` with sensible
/// permissive defaults so the model shows up in the picker and can be
/// selected.  Runtime-behavior fields (context window, truncation, etc.)
/// are left as defaults; the model slug and display name are derived from
/// the provider-supplied `id`.
fn model_info_from_standard_entry(entry: OpenAiStandardModelEntry) -> ModelInfo {
    ModelInfo {
        slug: entry.id.clone(),
        display_name: entry.id.clone(),
        description: None,
        default_reasoning_level: Some(ReasoningEffort::Medium),
        supported_reasoning_levels: Vec::new(),
        shell_type: ConfigShellToolType::Default,
        visibility: ModelVisibility::List,
        supported_in_api: true,
        priority: 99,
        additional_speed_tiers: Vec::new(),
        service_tiers: Vec::new(),
        availability_nux: None,
        upgrade: None,
        base_instructions: String::new(),
        model_messages: None,
        supports_reasoning_summaries: false,
        default_reasoning_summary: ReasoningSummary::Auto,
        support_verbosity: false,
        default_verbosity: None,
        apply_patch_tool_type: None,
        web_search_tool_type: WebSearchToolType::Text,
        truncation_policy: TruncationPolicyConfig::bytes(/*limit*/ 10_000),
        supports_parallel_tool_calls: false,
        supports_image_detail_original: false,
        context_window: Some(272_000),
        max_context_window: Some(272_000),
        auto_compact_token_limit: None,
        effective_context_window_percent: 95,
        experimental_supported_tools: Vec::new(),
        input_modalities: default_input_modalities(),
        used_fallback_model_metadata: true,
        supports_search_tool: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthProvider;
    use crate::provider::RetryConfig;
    use async_trait::async_trait;
    use codex_client::Request;
    use codex_client::Response;
    use codex_client::StreamResponse;
    use codex_client::TransportError;
    use http::HeaderMap;
    use http::StatusCode;
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Clone)]
    struct CapturingTransport {
        last_request: Arc<Mutex<Option<Request>>>,
        body: Arc<ModelsResponse>,
        /// When set, the transport returns these raw bytes instead of
        /// serializing `body`. Used to test fallback response shapes.
        raw_body: Option<Vec<u8>>,
        etag: Option<String>,
    }

    impl Default for CapturingTransport {
        fn default() -> Self {
            Self {
                last_request: Arc::new(Mutex::new(None)),
                body: Arc::new(ModelsResponse { models: Vec::new() }),
                raw_body: None,
                etag: None,
            }
        }
    }

    #[async_trait]
    impl HttpTransport for CapturingTransport {
        async fn execute(&self, req: Request) -> Result<Response, TransportError> {
            *self.last_request.lock().unwrap() = Some(req);
            let body = match &self.raw_body {
                Some(raw) => raw.clone(),
                None => serde_json::to_vec(&*self.body).unwrap(),
            };
            let mut headers = HeaderMap::new();
            if let Some(etag) = &self.etag {
                headers.insert(ETAG, etag.parse().unwrap());
            }
            Ok(Response {
                status: StatusCode::OK,
                headers,
                body: body.into(),
            })
        }

        async fn stream(&self, _req: Request) -> Result<StreamResponse, TransportError> {
            Err(TransportError::Build("stream should not run".to_string()))
        }
    }

    #[derive(Clone, Default)]
    struct DummyAuth;

    impl AuthProvider for DummyAuth {
        fn add_auth_headers(&self, _headers: &mut HeaderMap) {}
    }

    fn provider(base_url: &str) -> Provider {
        Provider {
            name: "test".to_string(),
            base_url: base_url.to_string(),
            query_params: None,
            headers: HeaderMap::new(),
            retry: RetryConfig {
                max_attempts: 1,
                base_delay: Duration::from_millis(1),
                retry_429: false,
                retry_5xx: true,
                retry_transport: true,
            },
            stream_idle_timeout: Duration::from_secs(1),
        }
    }

    #[tokio::test]
    async fn appends_client_version_query() {
        let response = ModelsResponse { models: Vec::new() };

        let transport = CapturingTransport {
            last_request: Arc::new(Mutex::new(None)),
            body: Arc::new(response),
            etag: None,
            ..Default::default()
        };

        let client = ModelsClient::new(
            transport.clone(),
            provider("https://example.com/api/codex"),
            Arc::new(DummyAuth),
        );

        let (models, _) = client
            .list_models("0.99.0", HeaderMap::new())
            .await
            .expect("request should succeed");

        assert_eq!(models.len(), 0);

        let url = transport
            .last_request
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .url
            .clone();
        assert_eq!(
            url,
            "https://example.com/api/codex/models?client_version=0.99.0"
        );
    }

    #[tokio::test]
    async fn parses_models_response() {
        let response = ModelsResponse {
            models: vec![
                serde_json::from_value(json!({
                    "slug": "gpt-test",
                    "display_name": "gpt-test",
                    "description": "desc",
                    "default_reasoning_level": "medium",
                    "supported_reasoning_levels": [{"effort": "low", "description": "low"}, {"effort": "medium", "description": "medium"}, {"effort": "high", "description": "high"}],
                    "shell_type": "shell_command",
                    "visibility": "list",
                    "minimal_client_version": [0, 99, 0],
                    "supported_in_api": true,
                    "priority": 1,
                    "upgrade": null,
                    "base_instructions": "base instructions",
                    "supports_reasoning_summaries": false,
                    "support_verbosity": false,
                    "default_verbosity": null,
                    "apply_patch_tool_type": null,
                    "truncation_policy": {"mode": "bytes", "limit": 10_000},
                    "supports_parallel_tool_calls": false,
                    "supports_image_detail_original": false,
                    "context_window": 272_000,
                    "experimental_supported_tools": [],
                }))
                .unwrap(),
            ],
        };

        let transport = CapturingTransport {
            last_request: Arc::new(Mutex::new(None)),
            body: Arc::new(response),
            etag: None,
            ..Default::default()
        };

        let client = ModelsClient::new(
            transport,
            provider("https://example.com/api/codex"),
            Arc::new(DummyAuth),
        );

        let (models, _) = client
            .list_models("0.99.0", HeaderMap::new())
            .await
            .expect("request should succeed");

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slug, "gpt-test");
        assert_eq!(models[0].supported_in_api, true);
        assert_eq!(models[0].priority, 1);
    }

    #[tokio::test]
    async fn list_models_includes_etag() {
        let response = ModelsResponse { models: Vec::new() };

        let transport = CapturingTransport {
            last_request: Arc::new(Mutex::new(None)),
            body: Arc::new(response),
            etag: Some("\"abc\"".to_string()),
            ..Default::default()
        };

        let client = ModelsClient::new(
            transport,
            provider("https://example.com/api/codex"),
            Arc::new(DummyAuth),
        );

        let (models, etag) = client
            .list_models("0.1.0", HeaderMap::new())
            .await
            .expect("request should succeed");

        assert_eq!(models.len(), 0);
        assert_eq!(etag, Some("\"abc\"".to_string()));
    }

    #[tokio::test]
    async fn list_models_falls_back_to_standard_openai_format() {
        let body = json!({
            "object": "list",
            "data": [
                {"id": "deepseek-chat", "object": "model", "created": 1, "owned_by": "deepseek"},
                {"id": "deepseek-reasoner", "object": "model", "created": 2, "owned_by": "deepseek"}
            ]
        });

        let transport = CapturingTransport {
            last_request: Arc::new(Mutex::new(None)),
            body: Arc::new(ModelsResponse { models: Vec::new() }),
            raw_body: Some(serde_json::to_vec(&body).unwrap()),
            etag: None,
        };

        let client = ModelsClient::new(
            transport,
            provider("https://api.deepseek.com/v1"),
            Arc::new(DummyAuth),
        );

        let (models, _) = client
            .list_models("0.1.0", HeaderMap::new())
            .await
            .expect("request should succeed");

        assert_eq!(models.len(), 2);
        assert_eq!(models[0].slug, "deepseek-chat");
        assert_eq!(models[0].display_name, "deepseek-chat");
        assert_eq!(models[0].visibility, ModelVisibility::List);
        assert_eq!(models[0].supported_in_api, true);
        assert_eq!(models[1].slug, "deepseek-reasoner");
    }

    #[tokio::test]
    async fn list_models_still_parses_codex_format() {
        let body = json!({
            "models": [
                {
                    "slug": "gpt-5.5",
                    "display_name": "GPT-5.5",
                    "description": "desc",
                    "default_reasoning_level": "medium",
                    "supported_reasoning_levels": [],
                    "shell_type": "shell_command",
                    "visibility": "list",
                    "supported_in_api": true,
                    "priority": 1,
                    "upgrade": null,
                    "base_instructions": "base",
                    "supports_reasoning_summaries": false,
                    "support_verbosity": false,
                    "default_verbosity": null,
                    "apply_patch_tool_type": null,
                    "truncation_policy": {"mode": "bytes", "limit": 10000},
                    "supports_parallel_tool_calls": false,
                    "supports_image_detail_original": false,
                    "context_window": 272000,
                    "experimental_supported_tools": [],
                }
            ]
        });

        let transport = CapturingTransport {
            last_request: Arc::new(Mutex::new(None)),
            body: Arc::new(ModelsResponse { models: Vec::new() }),
            raw_body: Some(serde_json::to_vec(&body).unwrap()),
            etag: None,
        };

        let client = ModelsClient::new(
            transport,
            provider("https://api.example.com/v1"),
            Arc::new(DummyAuth),
        );

        let (models, _) = client
            .list_models("0.1.0", HeaderMap::new())
            .await
            .expect("request should succeed");

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slug, "gpt-5.5");
    }
}
