use codex_model_provider_info::DEFAULT_LMSTUDIO_PORT;
use codex_model_provider_info::DEFAULT_OLLAMA_PORT;
use codex_model_provider_info::LMSTUDIO_OSS_PROVIDER_ID;
use codex_model_provider_info::ModelProviderInfo;
use codex_model_provider_info::OLLAMA_OSS_PROVIDER_ID;
use codex_model_provider_info::OPENAI_PROVIDER_ID;
use codex_model_provider_info::WireApi;
use thiserror::Error;

const WIRE_API_PRIORITY: [WireApi; 3] = [
    WireApi::AnthropicMessages,
    WireApi::Responses,
    WireApi::OpenAiChatCompletions,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAuthKind {
    ManagedOpenAi,
    ApiKey,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpoint {
    pub wire_api: WireApi,
    pub base_url: Option<String>,
    pub supports_websockets: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDescriptor {
    pub id: String,
    pub display_name: String,
    pub aliases: Vec<String>,
    pub auth_kind: ProviderAuthKind,
    pub env_key: Option<String>,
    pub env_key_instructions: Option<String>,
    pub endpoints: Vec<ProviderEndpoint>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProviderCatalogError {
    #[error("provider `{provider_id}` does not support wire_api `{wire_api}`")]
    UnsupportedWireApi {
        provider_id: String,
        wire_api: WireApi,
    },

    #[error("provider `{provider_id}` does not define a base_url for wire_api `{wire_api}`")]
    MissingBaseUrl {
        provider_id: String,
        wire_api: WireApi,
    },
}

impl ProviderDescriptor {
    pub fn resolve_wire_api(
        &self,
        explicit_wire_api: Option<WireApi>,
    ) -> Result<WireApi, ProviderCatalogError> {
        resolve_preferred_wire_api(&self.id, &self.endpoints, explicit_wire_api)
    }

    pub fn supports_wire_api(&self, wire_api: WireApi) -> bool {
        self.endpoints
            .iter()
            .any(|endpoint| endpoint.wire_api == wire_api)
    }

    pub fn to_model_provider_info(
        &self,
        explicit_wire_api: Option<WireApi>,
        base_url_override: Option<String>,
    ) -> Result<ModelProviderInfo, ProviderCatalogError> {
        let wire_api = self.resolve_wire_api(explicit_wire_api)?;
        let endpoint = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.wire_api == wire_api)
            .expect("resolved wire_api should map to an endpoint");

        if self.auth_kind == ProviderAuthKind::ManagedOpenAi {
            return Ok(ModelProviderInfo::create_openai_provider(
                base_url_override.or_else(|| endpoint.base_url.clone()),
            ));
        }

        let base_url = base_url_override.or_else(|| endpoint.base_url.clone());
        if base_url.is_none() {
            return Err(ProviderCatalogError::MissingBaseUrl {
                provider_id: self.id.clone(),
                wire_api,
            });
        }

        Ok(ModelProviderInfo {
            name: self.display_name.clone(),
            base_url,
            env_key: self.env_key.clone(),
            env_key_instructions: self.env_key_instructions.clone(),
            experimental_bearer_token: None,
            auth: None,
            aws: None,
            wire_api,
            query_params: None,
            http_headers: None,
            env_http_headers: None,
            request_max_retries: None,
            stream_max_retries: None,
            stream_idle_timeout_ms: None,
            websocket_connect_timeout_ms: None,
            requires_openai_auth: false,
            supports_websockets: endpoint.supports_websockets,
        })
    }

    fn matches_lookup(&self, lookup: &str) -> bool {
        let lookup = canonicalize_provider_lookup(lookup);
        canonicalize_provider_lookup(&self.id) == lookup
            || canonicalize_provider_lookup(&self.display_name) == lookup
            || self
                .aliases
                .iter()
                .any(|alias| canonicalize_provider_lookup(alias) == lookup)
    }
}

pub fn canonicalize_provider_lookup(value: &str) -> String {
    value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

pub fn resolve_preferred_wire_api(
    provider_id: &str,
    endpoints: &[ProviderEndpoint],
    explicit_wire_api: Option<WireApi>,
) -> Result<WireApi, ProviderCatalogError> {
    if let Some(wire_api) = explicit_wire_api {
        return endpoints
            .iter()
            .find(|endpoint| endpoint.wire_api == wire_api)
            .map(|endpoint| endpoint.wire_api)
            .ok_or_else(|| ProviderCatalogError::UnsupportedWireApi {
                provider_id: provider_id.to_string(),
                wire_api,
            });
    }

    WIRE_API_PRIORITY
        .into_iter()
        .find(|wire_api| {
            endpoints
                .iter()
                .any(|endpoint| endpoint.wire_api == *wire_api)
        })
        .ok_or_else(|| ProviderCatalogError::UnsupportedWireApi {
            provider_id: provider_id.to_string(),
            wire_api: WireApi::Responses,
        })
}

pub fn resolve_curated_provider(lookup: &str) -> Option<ProviderDescriptor> {
    curated_provider_catalog()
        .into_iter()
        .find(|provider| provider.matches_lookup(lookup))
}

pub fn curated_provider_catalog() -> Vec<ProviderDescriptor> {
    vec![
        ProviderDescriptor {
            id: OPENAI_PROVIDER_ID.to_string(),
            display_name: "OpenAI".to_string(),
            aliases: vec!["chatgpt".to_string()],
            auth_kind: ProviderAuthKind::ManagedOpenAi,
            env_key: None,
            env_key_instructions: None,
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::Responses,
                base_url: None,
                supports_websockets: true,
            }],
        },
        ProviderDescriptor {
            id: "anthropic".to_string(),
            display_name: "Anthropic".to_string(),
            aliases: vec!["claude".to_string()],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("ANTHROPIC_API_KEY".to_string()),
            env_key_instructions: Some(
                "Create an Anthropic API key and export ANTHROPIC_API_KEY.".to_string(),
            ),
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::AnthropicMessages,
                base_url: Some("https://api.anthropic.com/v1".to_string()),
                supports_websockets: false,
            }],
        },
        ProviderDescriptor {
            id: "deepseek".to_string(),
            display_name: "DeepSeek".to_string(),
            aliases: vec![],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("DEEPSEEK_API_KEY".to_string()),
            env_key_instructions: Some(
                "Create a DeepSeek API key and export DEEPSEEK_API_KEY.".to_string(),
            ),
            endpoints: vec![
                ProviderEndpoint {
                    wire_api: WireApi::AnthropicMessages,
                    base_url: Some("https://api.deepseek.com/anthropic".to_string()),
                    supports_websockets: false,
                },
                ProviderEndpoint {
                    wire_api: WireApi::OpenAiChatCompletions,
                    base_url: Some("https://api.deepseek.com/v1".to_string()),
                    supports_websockets: false,
                },
            ],
        },
        ProviderDescriptor {
            id: "groq".to_string(),
            display_name: "Groq".to_string(),
            aliases: vec![],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("GROQ_API_KEY".to_string()),
            env_key_instructions: Some(
                "Create a Groq API key and export GROQ_API_KEY.".to_string(),
            ),
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::OpenAiChatCompletions,
                base_url: Some("https://api.groq.com/openai/v1".to_string()),
                supports_websockets: false,
            }],
        },
        ProviderDescriptor {
            id: "openrouter".to_string(),
            display_name: "OpenRouter".to_string(),
            aliases: vec!["open-router".to_string()],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("OPENROUTER_API_KEY".to_string()),
            env_key_instructions: Some(
                "Create an OpenRouter API key and export OPENROUTER_API_KEY.".to_string(),
            ),
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::OpenAiChatCompletions,
                base_url: Some("https://openrouter.ai/api/v1".to_string()),
                supports_websockets: false,
            }],
        },
        ProviderDescriptor {
            id: "zai".to_string(),
            display_name: "Z.AI".to_string(),
            aliases: vec!["z.ai".to_string(), "glm".to_string(), "zhipu".to_string()],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("ZHIPU_API_KEY".to_string()),
            env_key_instructions: Some(
                "Create a Z.AI API key and export ZHIPU_API_KEY.".to_string(),
            ),
            endpoints: vec![
                ProviderEndpoint {
                    wire_api: WireApi::AnthropicMessages,
                    base_url: Some("https://api.z.ai/api/anthropic".to_string()),
                    supports_websockets: false,
                },
                ProviderEndpoint {
                    wire_api: WireApi::OpenAiChatCompletions,
                    base_url: Some("https://api.z.ai/api/paas/v4".to_string()),
                    supports_websockets: false,
                },
            ],
        },
        ProviderDescriptor {
            id: OLLAMA_OSS_PROVIDER_ID.to_string(),
            display_name: "Ollama".to_string(),
            aliases: vec![],
            auth_kind: ProviderAuthKind::None,
            env_key: None,
            env_key_instructions: None,
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::Responses,
                base_url: Some(format!("http://localhost:{DEFAULT_OLLAMA_PORT}/v1")),
                supports_websockets: false,
            }],
        },
        ProviderDescriptor {
            id: LMSTUDIO_OSS_PROVIDER_ID.to_string(),
            display_name: "LM Studio".to_string(),
            aliases: vec!["lm-studio".to_string(), "lm studio".to_string()],
            auth_kind: ProviderAuthKind::None,
            env_key: None,
            env_key_instructions: None,
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::Responses,
                base_url: Some(format!("http://localhost:{DEFAULT_LMSTUDIO_PORT}/v1")),
                supports_websockets: false,
            }],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::ProviderAuthKind;
    use super::ProviderCatalogError;
    use super::ProviderDescriptor;
    use super::ProviderEndpoint;
    use super::canonicalize_provider_lookup;
    use super::resolve_curated_provider;
    use codex_model_provider_info::WireApi;
    use pretty_assertions::assert_eq;

    #[test]
    fn canonicalize_provider_lookup_ignores_spacing_and_punctuation() {
        assert_eq!(canonicalize_provider_lookup("Z.AI"), "zai");
        assert_eq!(canonicalize_provider_lookup("LM Studio"), "lmstudio");
    }

    #[test]
    fn resolve_curated_provider_supports_aliases() {
        let provider = resolve_curated_provider("z.ai").expect("z.ai provider");

        assert_eq!(provider.id, "zai");
        assert_eq!(provider.display_name, "Z.AI");
    }

    #[test]
    fn resolve_wire_api_prefers_anthropic_over_openai_compatible_variants() {
        let provider = ProviderDescriptor {
            id: "glm".to_string(),
            display_name: "GLM".to_string(),
            aliases: vec![],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("GLM_API_KEY".to_string()),
            env_key_instructions: None,
            endpoints: vec![
                ProviderEndpoint {
                    wire_api: WireApi::OpenAiChatCompletions,
                    base_url: Some("https://openai.example/v1".to_string()),
                    supports_websockets: false,
                },
                ProviderEndpoint {
                    wire_api: WireApi::AnthropicMessages,
                    base_url: Some("https://anthropic.example/v1".to_string()),
                    supports_websockets: false,
                },
            ],
        };

        assert_eq!(
            provider.resolve_wire_api(None).expect("preferred wire_api"),
            WireApi::AnthropicMessages
        );
    }

    #[test]
    fn curated_deepseek_and_zai_prefer_anthropic_but_allow_openai_override() {
        for provider_id in ["deepseek", "z.ai"] {
            let provider = resolve_curated_provider(provider_id).expect("curated provider");

            assert_eq!(
                provider.resolve_wire_api(None).expect("preferred wire_api"),
                WireApi::AnthropicMessages,
            );
            assert_eq!(
                provider
                    .resolve_wire_api(Some(WireApi::OpenAiChatCompletions))
                    .expect("explicit openai-compatible override"),
                WireApi::OpenAiChatCompletions,
            );
        }
    }

    #[test]
    fn resolve_wire_api_rejects_unsupported_explicit_choice() {
        let provider = resolve_curated_provider("anthropic").expect("anthropic provider");

        assert_eq!(
            provider
                .resolve_wire_api(Some(WireApi::Responses))
                .expect_err("unsupported responses wire_api"),
            ProviderCatalogError::UnsupportedWireApi {
                provider_id: "anthropic".to_string(),
                wire_api: WireApi::Responses,
            }
        );
    }

    #[test]
    fn openai_descriptor_builds_built_in_openai_provider() {
        let provider = resolve_curated_provider("openai").expect("openai provider");
        let info = provider
            .to_model_provider_info(None, Some("https://example.com/v1".to_string()))
            .expect("model provider info");

        assert_eq!(info.requires_openai_auth, true);
        assert_eq!(info.supports_websockets, true);
        assert_eq!(info.base_url, Some("https://example.com/v1".to_string()));
        assert_eq!(info.wire_api, WireApi::Responses);
    }

    #[test]
    fn custom_provider_builds_chat_completions_provider_info() {
        let provider = ProviderDescriptor {
            id: "deepseek-alt".to_string(),
            display_name: "DeepSeek Alt".to_string(),
            aliases: vec![],
            auth_kind: ProviderAuthKind::ApiKey,
            env_key: Some("DEEPSEEK_ALT_API_KEY".to_string()),
            env_key_instructions: Some("export DEEPSEEK_ALT_API_KEY".to_string()),
            endpoints: vec![ProviderEndpoint {
                wire_api: WireApi::OpenAiChatCompletions,
                base_url: Some("https://deepseek.example/v1".to_string()),
                supports_websockets: false,
            }],
        };

        let info = provider
            .to_model_provider_info(None, None)
            .expect("model provider info");

        assert_eq!(info.name, "DeepSeek Alt");
        assert_eq!(
            info.base_url,
            Some("https://deepseek.example/v1".to_string())
        );
        assert_eq!(info.env_key, Some("DEEPSEEK_ALT_API_KEY".to_string()));
        assert_eq!(info.wire_api, WireApi::OpenAiChatCompletions);
        assert_eq!(info.requires_openai_auth, false);
    }
}
