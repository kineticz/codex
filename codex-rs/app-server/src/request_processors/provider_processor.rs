use crate::config_manager::ConfigManager;
use crate::error_code::internal_error;
use crate::error_code::invalid_request;
use crate::request_processors::ConfigRequestProcessor;
use codex_app_server_protocol::ClientResponsePayload;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_protocol::ProviderAuthKind;
use codex_app_server_protocol::ProviderConnectParams;
use codex_app_server_protocol::ProviderConnectResponse;
use codex_app_server_protocol::ProviderConnectTarget;
use codex_app_server_protocol::ProviderCustomAuth;
use codex_app_server_protocol::ProviderDefaultSetParams;
use codex_app_server_protocol::ProviderDefaultSetResponse;
use codex_app_server_protocol::ProviderDetails;
use codex_app_server_protocol::ProviderDisconnectParams;
use codex_app_server_protocol::ProviderDisconnectResponse;
use codex_app_server_protocol::ProviderEndpoint;
use codex_app_server_protocol::ProviderListParams;
use codex_app_server_protocol::ProviderListResponse;
use codex_app_server_protocol::ProviderReadParams;
use codex_app_server_protocol::ProviderReadResponse;
use codex_app_server_protocol::ProviderSecretInput;
use codex_app_server_protocol::ProviderSummary;
use codex_app_server_protocol::ProviderWireApi;
use codex_core::config::Config;
use codex_model_provider_info::ModelProviderInfo;
use codex_provider_connect::ConfigPatchError;
use codex_provider_connect::ConnectProviderRequest;
use codex_provider_connect::CustomProviderAuth as CoreCustomProviderAuth;
use codex_provider_connect::CustomProviderDefinition;
use codex_provider_connect::ProviderAuthKind as CoreProviderAuthKind;
use codex_provider_connect::ProviderConnectError;
use codex_provider_connect::ProviderConnectTarget as CoreProviderConnectTarget;
use codex_provider_connect::ProviderConnectionManager;
use codex_provider_connect::ProviderDescriptor;
use codex_provider_connect::ProviderEndpoint as CoreProviderEndpoint;
use codex_provider_connect::ProviderSecret;
use codex_provider_connect::curated_provider_catalog;
use codex_provider_connect::resolve_curated_provider;
use codex_utils_absolute_path::AbsolutePathBuf;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use tokio::task;
use toml::Value as TomlValue;

#[derive(Clone)]
pub(crate) struct ProviderRequestProcessor {
    config_manager: ConfigManager,
    config_processor: ConfigRequestProcessor,
    provider_connection_manager: ProviderConnectionManager,
}

#[derive(Default)]
struct UserProviderConfigSnapshot {
    configured_provider_ids: BTreeSet<String>,
}

impl ProviderRequestProcessor {
    pub(crate) fn new(
        config_manager: ConfigManager,
        config_processor: ConfigRequestProcessor,
    ) -> Self {
        let codex_home =
            AbsolutePathBuf::from_absolute_path(config_manager.codex_home().to_path_buf())
                .expect("config manager codex_home should be absolute");
        Self {
            config_manager,
            config_processor,
            provider_connection_manager: ProviderConnectionManager::from_codex_home(codex_home),
        }
    }

    pub(crate) async fn provider_list(
        &self,
        params: ProviderListParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        self.provider_list_inner(params)
            .await
            .map(|response| Some(response.into()))
    }

    pub(crate) async fn provider_read(
        &self,
        params: ProviderReadParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        self.provider_read_inner(params)
            .await
            .map(|response| Some(response.into()))
    }

    pub(crate) async fn provider_connect(
        &self,
        params: ProviderConnectParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        let manager = self.provider_connection_manager.clone();
        let request = map_connect_params(params)?;
        let result = task::spawn_blocking(move || manager.connect(request))
            .await
            .map_err(|err| internal_error(format!("provider connect task panicked: {err}")))?
            .map_err(map_provider_connect_error)?;

        self.config_processor.on_user_config_changed().await;

        let provider = self
            .provider_details(&result.provider_id)
            .await?
            .ok_or_else(|| internal_error("connected provider missing from provider registry"))?;

        Ok(Some(
            ProviderConnectResponse {
                provider,
                config_path: to_absolute_path_buf(result.config_path)?,
                stored_secret: result.stored_secret,
            }
            .into(),
        ))
    }

    pub(crate) async fn provider_disconnect(
        &self,
        params: ProviderDisconnectParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        let manager = self.provider_connection_manager.clone();
        let provider_id = params.provider_id;
        let result = task::spawn_blocking(move || manager.disconnect(&provider_id))
            .await
            .map_err(|err| internal_error(format!("provider disconnect task panicked: {err}")))?
            .map_err(map_provider_connect_error)?;

        self.config_processor.on_user_config_changed().await;

        Ok(Some(
            ProviderDisconnectResponse {
                provider_id: result.provider_id,
                config_path: to_absolute_path_buf(result.config_path)?,
                removed_from_config: result.removed_from_config,
                removed_secret: result.removed_secret,
            }
            .into(),
        ))
    }

    pub(crate) async fn provider_default_set(
        &self,
        params: ProviderDefaultSetParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        let config = self
            .config_manager
            .load_latest_config(/*fallback_cwd*/ None)
            .await
            .map_err(|err| internal_error(format!("failed to load config: {err}")))?;
        if !config.model_providers.contains_key(&params.provider_id) {
            return Err(invalid_request(format!(
                "provider `{}` is not configured",
                params.provider_id
            )));
        }

        let manager = self.provider_connection_manager.clone();
        let provider_id = params.provider_id.clone();
        let model = params.model.clone();
        let config_path = task::spawn_blocking(move || manager.set_default(&provider_id, model))
            .await
            .map_err(|err| internal_error(format!("provider default task panicked: {err}")))?
            .map_err(map_provider_connect_error)?;

        self.config_processor.on_user_config_changed().await;

        Ok(Some(
            ProviderDefaultSetResponse {
                provider_id: params.provider_id,
                model: params.model,
                config_path: to_absolute_path_buf(config_path)?,
            }
            .into(),
        ))
    }

    async fn provider_list_inner(
        &self,
        params: ProviderListParams,
    ) -> Result<ProviderListResponse, JSONRPCErrorError> {
        let config = self
            .config_manager
            .load_latest_config(/*fallback_cwd*/ None)
            .await
            .map_err(|err| internal_error(format!("failed to load config: {err}")))?;
        let manager = self.provider_connection_manager.clone();
        task::spawn_blocking(move || build_provider_list_response(config, manager, params))
            .await
            .map_err(|err| internal_error(format!("provider list task panicked: {err}")))?
    }

    async fn provider_read_inner(
        &self,
        params: ProviderReadParams,
    ) -> Result<ProviderReadResponse, JSONRPCErrorError> {
        let provider = self
            .provider_details(&params.provider_id)
            .await?
            .ok_or_else(|| {
                invalid_request(format!("provider `{}` not found", params.provider_id))
            })?;
        Ok(ProviderReadResponse { provider })
    }

    async fn provider_details(
        &self,
        provider_id: &str,
    ) -> Result<Option<ProviderDetails>, JSONRPCErrorError> {
        let config = self
            .config_manager
            .load_latest_config(/*fallback_cwd*/ None)
            .await
            .map_err(|err| internal_error(format!("failed to load config: {err}")))?;
        let manager = self.provider_connection_manager.clone();
        let provider_id = provider_id.to_string();
        task::spawn_blocking(move || build_provider_details_response(config, manager, &provider_id))
            .await
            .map_err(|err| internal_error(format!("provider read task panicked: {err}")))?
    }
}

fn build_provider_list_response(
    config: Config,
    provider_connection_manager: ProviderConnectionManager,
    params: ProviderListParams,
) -> Result<ProviderListResponse, JSONRPCErrorError> {
    let entries = collect_provider_entries(&config, &provider_connection_manager)?;
    paginate_provider_summaries(entries, params)
}

fn build_provider_details_response(
    config: Config,
    provider_connection_manager: ProviderConnectionManager,
    provider_id: &str,
) -> Result<Option<ProviderDetails>, JSONRPCErrorError> {
    let entries = collect_provider_entries(&config, &provider_connection_manager)?;
    if let Some(entry) = entries.iter().find(|entry| entry.id == provider_id) {
        return Ok(Some(entry.clone()));
    }

    if let Some(curated) = resolve_curated_provider(provider_id)
        && let Some(entry) = entries.iter().find(|entry| entry.id == curated.id)
    {
        return Ok(Some(entry.clone()));
    }

    Ok(None)
}

fn collect_provider_entries(
    config: &Config,
    provider_connection_manager: &ProviderConnectionManager,
) -> Result<Vec<ProviderDetails>, JSONRPCErrorError> {
    let curated_catalog = curated_provider_catalog();
    let curated_by_id = curated_catalog
        .iter()
        .map(|descriptor| (descriptor.id.clone(), descriptor.clone()))
        .collect::<HashMap<String, ProviderDescriptor>>();
    let snapshot =
        read_user_provider_config_snapshot(provider_connection_manager.config_path().as_path())?;

    let mut ordered_ids = curated_catalog
        .iter()
        .map(|descriptor| descriptor.id.clone())
        .collect::<Vec<_>>();
    let mut extra_ids = config
        .model_providers
        .keys()
        .filter(|id| !curated_by_id.contains_key(*id))
        .cloned()
        .collect::<Vec<_>>();
    extra_ids.sort();
    ordered_ids.extend(extra_ids);

    ordered_ids
        .into_iter()
        .map(|id| {
            build_provider_details_entry(
                &id,
                config,
                &snapshot,
                &curated_by_id,
                provider_connection_manager,
            )
        })
        .collect()
}

fn build_provider_details_entry(
    provider_id: &str,
    config: &Config,
    snapshot: &UserProviderConfigSnapshot,
    curated_by_id: &HashMap<String, ProviderDescriptor>,
    provider_connection_manager: &ProviderConnectionManager,
) -> Result<ProviderDetails, JSONRPCErrorError> {
    let config_info = config.model_providers.get(provider_id).cloned();
    let curated = curated_by_id.get(provider_id);

    let (display_name, aliases, auth_kind, env_key, env_key_instructions, endpoints) =
        if let Some(info) = config_info.as_ref() {
            (
                if info.name.is_empty() {
                    curated
                        .map(|descriptor| descriptor.display_name.clone())
                        .unwrap_or_else(|| provider_id.to_string())
                } else {
                    info.name.clone()
                },
                curated
                    .map(|descriptor| descriptor.aliases.clone())
                    .unwrap_or_default(),
                curated
                    .map(|descriptor| provider_auth_kind_from_descriptor(descriptor.auth_kind))
                    .unwrap_or_else(|| provider_auth_kind_from_info(info)),
                info.env_key
                    .clone()
                    .or_else(|| curated.and_then(|descriptor| descriptor.env_key.clone())),
                info.env_key_instructions.clone().or_else(|| {
                    curated.and_then(|descriptor| descriptor.env_key_instructions.clone())
                }),
                curated
                    .map(|descriptor| merged_curated_provider_endpoints(descriptor, Some(info)))
                    .unwrap_or_else(|| {
                        vec![ProviderEndpoint {
                            wire_api: provider_wire_api_from_core(info.wire_api),
                            base_url: info.base_url.clone(),
                            supports_websockets: info.supports_websockets,
                        }]
                    }),
            )
        } else if let Some(descriptor) = curated {
            (
                descriptor.display_name.clone(),
                descriptor.aliases.clone(),
                provider_auth_kind_from_descriptor(descriptor.auth_kind),
                descriptor.env_key.clone(),
                descriptor.env_key_instructions.clone(),
                merged_curated_provider_endpoints(descriptor, None),
            )
        } else {
            return Err(invalid_request(format!(
                "provider `{provider_id}` not found"
            )));
        };

    let is_default = config.model_provider_id == provider_id;
    let has_stored_secret = provider_connection_manager
        .secret_store()
        .get(provider_id)
        .map_err(|err| internal_error(format!("failed to read provider secret state: {err}")))?
        .is_some();

    Ok(ProviderDetails {
        id: provider_id.to_string(),
        display_name,
        aliases,
        auth_kind,
        env_key,
        env_key_instructions,
        endpoints,
        is_configured: snapshot.configured_provider_ids.contains(provider_id),
        is_default,
        default_model: if is_default {
            config.model.clone()
        } else {
            None
        },
        has_stored_secret,
    })
}

fn merged_curated_provider_endpoints(
    descriptor: &ProviderDescriptor,
    configured_info: Option<&ModelProviderInfo>,
) -> Vec<ProviderEndpoint> {
    let configured_wire_api = configured_info.map(|info| info.wire_api);
    let mut selected = Vec::new();
    let mut remaining = Vec::new();

    for endpoint in &descriptor.endpoints {
        let is_selected = configured_wire_api == Some(endpoint.wire_api);
        let entry = ProviderEndpoint {
            wire_api: provider_wire_api_from_core(endpoint.wire_api),
            base_url: if is_selected {
                configured_info
                    .and_then(|info| info.base_url.clone())
                    .or_else(|| endpoint.base_url.clone())
            } else {
                endpoint.base_url.clone()
            },
            supports_websockets: if is_selected {
                configured_info
                    .map(|info| info.supports_websockets)
                    .unwrap_or(endpoint.supports_websockets)
            } else {
                endpoint.supports_websockets
            },
        };

        if is_selected {
            selected.push(entry);
        } else {
            remaining.push(entry);
        }
    }

    if selected.is_empty()
        && let Some(info) = configured_info
    {
        selected.push(ProviderEndpoint {
            wire_api: provider_wire_api_from_core(info.wire_api),
            base_url: info.base_url.clone(),
            supports_websockets: info.supports_websockets,
        });
    }

    selected.extend(remaining);
    selected
}

fn paginate_provider_summaries(
    providers: Vec<ProviderDetails>,
    params: ProviderListParams,
) -> Result<ProviderListResponse, JSONRPCErrorError> {
    let total = providers.len();
    if total == 0 {
        return Ok(ProviderListResponse {
            data: Vec::new(),
            next_cursor: None,
        });
    }

    let effective_limit = params.limit.unwrap_or(total as u32).max(1) as usize;
    let effective_limit = effective_limit.min(total);
    let start = match params.cursor {
        Some(cursor) => cursor
            .parse::<usize>()
            .map_err(|_| invalid_request(format!("invalid cursor: {cursor}")))?,
        None => 0,
    };
    if start > total {
        return Err(invalid_request(format!(
            "cursor {start} exceeds total providers {total}"
        )));
    }

    let end = start.saturating_add(effective_limit).min(total);
    let data = providers[start..end]
        .iter()
        .map(|provider| ProviderSummary {
            id: provider.id.clone(),
            display_name: provider.display_name.clone(),
            auth_kind: provider.auth_kind,
            supported_wire_apis: provider
                .endpoints
                .iter()
                .map(|endpoint| endpoint.wire_api)
                .collect(),
            default_base_url: provider
                .endpoints
                .first()
                .and_then(|endpoint| endpoint.base_url.clone()),
            is_configured: provider.is_configured,
            is_default: provider.is_default,
            has_stored_secret: provider.has_stored_secret,
        })
        .collect();
    let next_cursor = (end < total).then(|| end.to_string());
    Ok(ProviderListResponse { data, next_cursor })
}

fn provider_auth_kind_from_descriptor(auth_kind: CoreProviderAuthKind) -> ProviderAuthKind {
    match auth_kind {
        CoreProviderAuthKind::ManagedOpenAi => ProviderAuthKind::ManagedOpenAi,
        CoreProviderAuthKind::ApiKey => ProviderAuthKind::ApiKey,
        CoreProviderAuthKind::None => ProviderAuthKind::None,
    }
}

fn provider_auth_kind_from_info(info: &ModelProviderInfo) -> ProviderAuthKind {
    if info.requires_openai_auth {
        ProviderAuthKind::ManagedOpenAi
    } else if info.aws.is_some() {
        ProviderAuthKind::Aws
    } else if info.env_key.is_some()
        || info.experimental_bearer_token.is_some()
        || info.auth.is_some()
    {
        ProviderAuthKind::ApiKey
    } else {
        ProviderAuthKind::None
    }
}

fn read_user_provider_config_snapshot(
    config_path: &Path,
) -> Result<UserProviderConfigSnapshot, JSONRPCErrorError> {
    let contents = match fs::read_to_string(config_path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(UserProviderConfigSnapshot::default());
        }
        Err(err) => {
            return Err(internal_error(format!(
                "failed to read user provider config: {err}"
            )));
        }
    };

    let value: TomlValue = toml::from_str(&contents)
        .map_err(|err| internal_error(format!("failed to parse user provider config: {err}")))?;
    let configured_provider_ids = value
        .get("model_providers")
        .and_then(TomlValue::as_table)
        .map(|providers| providers.keys().cloned().collect())
        .unwrap_or_default();

    Ok(UserProviderConfigSnapshot {
        configured_provider_ids,
    })
}

fn map_connect_params(
    params: ProviderConnectParams,
) -> Result<ConnectProviderRequest, JSONRPCErrorError> {
    Ok(ConnectProviderRequest {
        target: match params.target {
            ProviderConnectTarget::Curated { lookup } => {
                CoreProviderConnectTarget::Curated { lookup }
            }
            ProviderConnectTarget::Custom {
                provider_id,
                display_name,
                auth,
                endpoints,
            } => CoreProviderConnectTarget::Custom(CustomProviderDefinition {
                provider_id,
                display_name,
                auth: match auth {
                    ProviderCustomAuth::ApiKey {
                        env_key,
                        env_key_instructions,
                    } => CoreCustomProviderAuth::ApiKey {
                        env_key,
                        env_key_instructions,
                    },
                    ProviderCustomAuth::None => CoreCustomProviderAuth::None,
                },
                endpoints: endpoints
                    .into_iter()
                    .map(|endpoint| CoreProviderEndpoint {
                        wire_api: provider_wire_api_to_core(endpoint.wire_api),
                        base_url: endpoint.base_url,
                        supports_websockets: endpoint.supports_websockets,
                    })
                    .collect(),
            }),
        },
        wire_api: params.wire_api.map(provider_wire_api_to_core),
        base_url_override: params.base_url,
        default_model: params.default_model,
        set_as_default: params.set_as_default,
        secret: params.secret.map(|secret| match secret {
            ProviderSecretInput::ApiKey { value } => ProviderSecret::ApiKey { value },
            ProviderSecretInput::BearerToken { value } => ProviderSecret::BearerToken { value },
        }),
    })
}

fn map_provider_connect_error(error: ProviderConnectError) -> JSONRPCErrorError {
    match error {
        ProviderConnectError::UnknownCuratedProvider { .. }
        | ProviderConnectError::InvalidCustomProvider { .. }
        | ProviderConnectError::Catalog(_)
        | ProviderConnectError::ConfigPatch(ConfigPatchError::InvalidProviderInfo { .. })
        | ProviderConnectError::ConfigPatch(ConfigPatchError::InvalidDocumentShape { .. }) => {
            invalid_request(error.to_string())
        }
        ProviderConnectError::ConfigPatch(ConfigPatchError::Serialize { .. })
        | ProviderConnectError::Io { .. } => internal_error(error.to_string()),
    }
}

fn to_absolute_path_buf(path: PathBuf) -> Result<AbsolutePathBuf, JSONRPCErrorError> {
    AbsolutePathBuf::from_absolute_path(path)
        .map_err(|err| internal_error(format!("failed to resolve absolute config path: {err}")))
}

fn provider_wire_api_to_core(value: ProviderWireApi) -> codex_model_provider_info::WireApi {
    match value {
        ProviderWireApi::Responses => codex_model_provider_info::WireApi::Responses,
        ProviderWireApi::AnthropicMessages => codex_model_provider_info::WireApi::AnthropicMessages,
        ProviderWireApi::OpenAiChatCompletions => {
            codex_model_provider_info::WireApi::OpenAiChatCompletions
        }
    }
}

fn provider_wire_api_from_core(value: codex_model_provider_info::WireApi) -> ProviderWireApi {
    match value {
        codex_model_provider_info::WireApi::Responses => ProviderWireApi::Responses,
        codex_model_provider_info::WireApi::AnthropicMessages => ProviderWireApi::AnthropicMessages,
        codex_model_provider_info::WireApi::OpenAiChatCompletions => {
            ProviderWireApi::OpenAiChatCompletions
        }
    }
}
