use crate::ConfigPatchError;
use crate::ProviderAuthKind;
use crate::ProviderCatalogError;
use crate::ProviderConfigPatch;
use crate::ProviderDescriptor;
use crate::ProviderEndpoint;
use crate::ProviderSecret;
use crate::ProviderSecretStore;
use crate::apply_provider_config_patch;
use crate::resolve_curated_provider;
use codex_config::CONFIG_TOML_FILE;
use codex_model_provider_info::ModelProviderInfo;
use codex_model_provider_info::WireApi;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_home_dir::find_codex_home;
use codex_utils_path::resolve_symlink_write_paths;
use codex_utils_path::write_atomically;
use std::fs;
use std::io;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;
use thiserror::Error;
use toml_edit::DocumentMut;
use toml_edit::Item as TomlItem;
use toml_edit::Table as TomlTable;
use toml_edit::Value as TomlEditValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomProviderAuth {
    ApiKey {
        env_key: Option<String>,
        env_key_instructions: Option<String>,
    },
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomProviderDefinition {
    pub provider_id: String,
    pub display_name: String,
    pub auth: CustomProviderAuth,
    pub endpoints: Vec<ProviderEndpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderConnectTarget {
    Curated { lookup: String },
    Custom(CustomProviderDefinition),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectProviderRequest {
    pub target: ProviderConnectTarget,
    pub wire_api: Option<WireApi>,
    pub base_url_override: Option<String>,
    pub default_model: Option<String>,
    pub set_as_default: bool,
    pub secret: Option<ProviderSecret>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConnectProviderResult {
    pub provider_id: String,
    pub provider_info: ModelProviderInfo,
    pub config_path: PathBuf,
    pub stored_secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisconnectProviderResult {
    pub provider_id: String,
    pub config_path: PathBuf,
    pub removed_from_config: bool,
    pub removed_secret: bool,
}

#[derive(Debug, Error)]
pub enum ProviderConnectError {
    #[error("unknown curated provider `{lookup}`")]
    UnknownCuratedProvider { lookup: String },

    #[error("custom provider `{provider_id}` is invalid: {message}")]
    InvalidCustomProvider {
        provider_id: String,
        message: String,
    },

    #[error(transparent)]
    Catalog(#[from] ProviderCatalogError),

    #[error(transparent)]
    ConfigPatch(#[from] ConfigPatchError),

    #[error("{context}: {source}")]
    Io {
        context: &'static str,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, Clone)]
pub struct ProviderConnectionManager {
    codex_home: AbsolutePathBuf,
    secret_store: ProviderSecretStore,
}

impl ProviderConnectionManager {
    pub fn from_codex_home(codex_home: AbsolutePathBuf) -> Self {
        let secret_store = ProviderSecretStore::from_codex_home(codex_home.clone());
        Self {
            codex_home,
            secret_store,
        }
    }

    pub fn in_default_codex_home() -> io::Result<Self> {
        Ok(Self::from_codex_home(find_codex_home()?))
    }

    pub fn config_path(&self) -> PathBuf {
        self.codex_home.as_path().join(CONFIG_TOML_FILE)
    }

    pub fn secret_store(&self) -> &ProviderSecretStore {
        &self.secret_store
    }

    pub fn connect(
        &self,
        request: ConnectProviderRequest,
    ) -> Result<ConnectProviderResult, ProviderConnectError> {
        let descriptor = resolve_provider_target(request.target)?;
        let provider_id = descriptor.id.clone();
        let provider_info = descriptor
            .to_model_provider_info(request.wire_api, request.base_url_override.clone())?;

        let config_path = self.config_path();
        let write_paths = resolve_symlink_write_paths(&config_path).map_err(|source| {
            ProviderConnectError::Io {
                context: "failed to resolve provider config path",
                source,
            }
        })?;
        let mut doc =
            read_or_create_document(write_paths.read_path.as_deref()).map_err(|source| {
                ProviderConnectError::Io {
                    context: "failed to read provider config",
                    source,
                }
            })?;

        apply_provider_config_patch(
            &mut doc,
            &ProviderConfigPatch {
                provider_id: provider_id.clone(),
                provider_info: provider_info.clone(),
                set_as_default: request.set_as_default,
                default_model: request.default_model,
            },
        )?;

        write_atomically(&write_paths.write_path, &doc.to_string()).map_err(|source| {
            ProviderConnectError::Io {
                context: "failed to write provider config",
                source,
            }
        })?;

        let stored_secret = request.secret.is_some();
        if let Some(secret) = request.secret {
            self.secret_store
                .set(&provider_id, secret)
                .map_err(|source| ProviderConnectError::Io {
                    context: "failed to store provider secret",
                    source,
                })?;
        }

        Ok(ConnectProviderResult {
            provider_id,
            provider_info,
            config_path,
            stored_secret,
        })
    }

    pub fn disconnect(
        &self,
        provider_id: &str,
    ) -> Result<DisconnectProviderResult, ProviderConnectError> {
        validate_provider_id(provider_id).map_err(|source| ProviderConnectError::Io {
            context: "failed to validate provider_id",
            source,
        })?;

        let config_path = self.config_path();
        let write_paths = resolve_symlink_write_paths(&config_path).map_err(|source| {
            ProviderConnectError::Io {
                context: "failed to resolve provider config path",
                source,
            }
        })?;
        let mut doc =
            read_or_create_document(write_paths.read_path.as_deref()).map_err(|source| {
                ProviderConnectError::Io {
                    context: "failed to read provider config",
                    source,
                }
            })?;
        let removed_from_config = remove_provider_configuration(&mut doc, provider_id);
        if removed_from_config {
            write_atomically(&write_paths.write_path, &doc.to_string()).map_err(|source| {
                ProviderConnectError::Io {
                    context: "failed to write provider config",
                    source,
                }
            })?;
        }

        let removed_secret =
            self.secret_store
                .delete(provider_id)
                .map_err(|source| ProviderConnectError::Io {
                    context: "failed to delete provider secret",
                    source,
                })?;

        Ok(DisconnectProviderResult {
            provider_id: provider_id.to_string(),
            config_path,
            removed_from_config,
            removed_secret,
        })
    }

    pub fn set_default(
        &self,
        provider_id: &str,
        model: Option<String>,
    ) -> Result<PathBuf, ProviderConnectError> {
        validate_provider_id(provider_id).map_err(|source| ProviderConnectError::Io {
            context: "failed to validate provider_id",
            source,
        })?;

        let config_path = self.config_path();
        let write_paths = resolve_symlink_write_paths(&config_path).map_err(|source| {
            ProviderConnectError::Io {
                context: "failed to resolve provider config path",
                source,
            }
        })?;
        let mut doc =
            read_or_create_document(write_paths.read_path.as_deref()).map_err(|source| {
                ProviderConnectError::Io {
                    context: "failed to read provider config",
                    source,
                }
            })?;

        let root = doc.as_table_mut();
        root.insert("model_provider", provider_id.into());
        if let Some(model) = model {
            root.insert("model", model.into());
        }

        write_atomically(&write_paths.write_path, &doc.to_string()).map_err(|source| {
            ProviderConnectError::Io {
                context: "failed to write provider config",
                source,
            }
        })?;

        Ok(config_path)
    }
}

fn resolve_provider_target(
    target: ProviderConnectTarget,
) -> Result<ProviderDescriptor, ProviderConnectError> {
    match target {
        ProviderConnectTarget::Curated { lookup } => resolve_curated_provider(&lookup)
            .ok_or(ProviderConnectError::UnknownCuratedProvider { lookup }),
        ProviderConnectTarget::Custom(custom) => custom.to_provider_descriptor(),
    }
}

impl CustomProviderDefinition {
    fn to_provider_descriptor(self) -> Result<ProviderDescriptor, ProviderConnectError> {
        let provider_id = self.provider_id.trim().to_string();
        if provider_id.is_empty() {
            return Err(ProviderConnectError::InvalidCustomProvider {
                provider_id,
                message: "provider_id must not be empty".to_string(),
            });
        }

        if self.display_name.trim().is_empty() {
            return Err(ProviderConnectError::InvalidCustomProvider {
                provider_id,
                message: "display_name must not be empty".to_string(),
            });
        }

        if self.endpoints.is_empty() {
            return Err(ProviderConnectError::InvalidCustomProvider {
                provider_id,
                message: "at least one endpoint is required".to_string(),
            });
        }

        let (auth_kind, env_key, env_key_instructions) = match self.auth {
            CustomProviderAuth::ApiKey {
                env_key,
                env_key_instructions,
            } => {
                let env_key = env_key.unwrap_or_else(|| default_env_key_for_provider(&provider_id));
                let env_key_instructions = env_key_instructions
                    .unwrap_or_else(|| format!("Set {env_key} to this provider's API key."));
                (
                    ProviderAuthKind::ApiKey,
                    Some(env_key),
                    Some(env_key_instructions),
                )
            }
            CustomProviderAuth::None => (ProviderAuthKind::None, None, None),
        };

        Ok(ProviderDescriptor {
            id: provider_id,
            display_name: self.display_name,
            aliases: Vec::new(),
            auth_kind,
            env_key,
            env_key_instructions,
            endpoints: self.endpoints,
        })
    }
}

fn default_env_key_for_provider(provider_id: &str) -> String {
    let mut env_key = String::new();
    let mut previous_was_separator = false;
    for ch in provider_id.chars() {
        if ch.is_ascii_alphanumeric() {
            env_key.push(ch.to_ascii_uppercase());
            previous_was_separator = false;
        } else if !previous_was_separator && !env_key.is_empty() {
            env_key.push('_');
            previous_was_separator = true;
        }
    }

    if env_key.ends_with('_') {
        env_key.pop();
    }

    format!("{env_key}_API_KEY")
}

fn read_or_create_document(config_path: Option<&Path>) -> io::Result<DocumentMut> {
    let Some(config_path) = config_path else {
        return Ok(DocumentMut::new());
    };

    match fs::read_to_string(config_path) {
        Ok(raw) => raw
            .parse::<DocumentMut>()
            .map_err(|err| io::Error::new(ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(err) => Err(err),
    }
}

fn remove_provider_configuration(doc: &mut DocumentMut, provider_id: &str) -> bool {
    let root = doc.as_table_mut();
    let mut mutated = false;

    let clears_active_selection = root
        .get("model_provider")
        .and_then(TomlItem::as_value)
        .and_then(TomlEditValue::as_str)
        == Some(provider_id);
    if clears_active_selection {
        mutated |= root.remove("model_provider").is_some();
        mutated |= root.remove("model").is_some();
    }

    let remove_model_providers_root =
        if let Some(model_providers_item) = root.get_mut("model_providers") {
            if let Some(model_providers) = ensure_table_for_read(model_providers_item) {
                mutated |= model_providers.remove(provider_id).is_some();
                model_providers.is_empty()
            } else {
                false
            }
        } else {
            false
        };
    if remove_model_providers_root {
        mutated |= root.remove("model_providers").is_some();
    }

    mutated
}

fn ensure_table_for_read(item: &mut TomlItem) -> Option<&mut TomlTable> {
    match item {
        TomlItem::Table(_) => {}
        TomlItem::Value(value) => {
            let inline = value.as_inline_table()?.clone();
            *item = TomlItem::Table(table_from_inline(&inline));
        }
        _ => return None,
    }

    item.as_table_mut()
}

fn table_from_inline(inline: &toml_edit::InlineTable) -> TomlTable {
    let mut table = new_implicit_table();
    for (key, value) in inline.iter() {
        let mut value = value.clone();
        value.decor_mut().set_suffix("");
        table.insert(key, TomlItem::Value(value));
    }
    table
}

fn new_implicit_table() -> TomlTable {
    let mut table = TomlTable::new();
    table.set_implicit(true);
    table
}

fn validate_provider_id(provider_id: &str) -> io::Result<&str> {
    if provider_id.trim().is_empty() {
        Err(io::Error::new(
            ErrorKind::InvalidInput,
            "provider_id must not be empty",
        ))
    } else {
        Ok(provider_id)
    }
}

#[cfg(test)]
mod tests {
    use super::ConnectProviderRequest;
    use super::CustomProviderAuth;
    use super::CustomProviderDefinition;
    use super::ProviderConnectTarget;
    use super::ProviderConnectionManager;
    use crate::ProviderEndpoint;
    use crate::ProviderSecret;
    use codex_config::CONFIG_TOML_FILE;
    use codex_model_provider_info::WireApi;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use pretty_assertions::assert_eq;
    use tempfile::TempDir;
    use toml::Value as TomlValue;

    #[test]
    fn connect_curated_provider_writes_config_and_secret() {
        let temp_dir = TempDir::new().expect("temp dir");
        let manager = manager_for_temp_dir(temp_dir.path());

        let result = manager
            .connect(ConnectProviderRequest {
                target: ProviderConnectTarget::Curated {
                    lookup: "deepseek".to_string(),
                },
                wire_api: None,
                base_url_override: None,
                default_model: Some("deepseek-reasoner".to_string()),
                set_as_default: true,
                secret: Some(ProviderSecret::ApiKey {
                    value: "secret-key".to_string(),
                }),
            })
            .expect("connect provider");

        assert_eq!(result.provider_id, "deepseek");
        assert_eq!(result.stored_secret, true);
        assert_eq!(
            manager.secret_store().get("deepseek").expect("read secret"),
            Some(ProviderSecret::ApiKey {
                value: "secret-key".to_string(),
            })
        );

        let actual = read_config(temp_dir.path());
        let expected: TomlValue = toml::from_str(
            r#"
model = "deepseek-reasoner"
model_provider = "deepseek"

[model_providers.deepseek]
base_url = "https://api.deepseek.com/anthropic"
env_key = "DEEPSEEK_API_KEY"
env_key_instructions = "Create a DeepSeek API key and export DEEPSEEK_API_KEY."
name = "DeepSeek"
requires_openai_auth = false
supports_websockets = false
wire_api = "anthropic-messages"
"#,
        )
        .expect("parse expected TOML");
        assert_eq!(actual, expected);
    }

    #[test]
    fn connect_curated_provider_honors_explicit_openai_override() {
        let temp_dir = TempDir::new().expect("temp dir");
        let manager = manager_for_temp_dir(temp_dir.path());

        manager
            .connect(ConnectProviderRequest {
                target: ProviderConnectTarget::Curated {
                    lookup: "deepseek".to_string(),
                },
                wire_api: Some(WireApi::OpenAiChatCompletions),
                base_url_override: None,
                default_model: Some("deepseek-chat".to_string()),
                set_as_default: true,
                secret: None,
            })
            .expect("connect provider");

        let actual = read_config(temp_dir.path());
        let expected: TomlValue = toml::from_str(
            r#"
model = "deepseek-chat"
model_provider = "deepseek"

[model_providers.deepseek]
base_url = "https://api.deepseek.com/v1"
env_key = "DEEPSEEK_API_KEY"
env_key_instructions = "Create a DeepSeek API key and export DEEPSEEK_API_KEY."
name = "DeepSeek"
requires_openai_auth = false
supports_websockets = false
wire_api = "openai-chat-completions"
"#,
        )
        .expect("parse expected TOML");

        assert_eq!(actual, expected);
    }

    #[test]
    fn connect_custom_provider_defaults_env_key_and_prefers_anthropic_endpoint() {
        let temp_dir = TempDir::new().expect("temp dir");
        let manager = manager_for_temp_dir(temp_dir.path());

        manager
            .connect(ConnectProviderRequest {
                target: ProviderConnectTarget::Custom(CustomProviderDefinition {
                    provider_id: "glm-edge".to_string(),
                    display_name: "GLM Edge".to_string(),
                    auth: CustomProviderAuth::ApiKey {
                        env_key: None,
                        env_key_instructions: None,
                    },
                    endpoints: vec![
                        ProviderEndpoint {
                            wire_api: WireApi::OpenAiChatCompletions,
                            base_url: Some("https://glm.example/openai/v1".to_string()),
                            supports_websockets: false,
                        },
                        ProviderEndpoint {
                            wire_api: WireApi::AnthropicMessages,
                            base_url: Some("https://glm.example/anthropic/v1".to_string()),
                            supports_websockets: false,
                        },
                    ],
                }),
                wire_api: None,
                base_url_override: None,
                default_model: Some("glm-5.1".to_string()),
                set_as_default: true,
                secret: None,
            })
            .expect("connect provider");

        let actual = read_config(temp_dir.path());
        let expected: TomlValue = toml::from_str(
            r#"
model = "glm-5.1"
model_provider = "glm-edge"

[model_providers.glm-edge]
base_url = "https://glm.example/anthropic/v1"
env_key = "GLM_EDGE_API_KEY"
env_key_instructions = "Set GLM_EDGE_API_KEY to this provider's API key."
name = "GLM Edge"
requires_openai_auth = false
supports_websockets = false
wire_api = "anthropic-messages"
"#,
        )
        .expect("parse expected TOML");
        assert_eq!(actual, expected);
    }

    #[test]
    fn disconnect_removes_provider_secret_and_active_selection() {
        let temp_dir = TempDir::new().expect("temp dir");
        let manager = manager_for_temp_dir(temp_dir.path());

        manager
            .connect(ConnectProviderRequest {
                target: ProviderConnectTarget::Curated {
                    lookup: "deepseek".to_string(),
                },
                wire_api: None,
                base_url_override: None,
                default_model: Some("deepseek-reasoner".to_string()),
                set_as_default: true,
                secret: Some(ProviderSecret::ApiKey {
                    value: "secret-key".to_string(),
                }),
            })
            .expect("connect provider");

        let result = manager.disconnect("deepseek").expect("disconnect provider");

        assert_eq!(result.removed_from_config, true);
        assert_eq!(result.removed_secret, true);
        assert_eq!(
            manager.secret_store().get("deepseek").expect("read secret"),
            None
        );
        assert_eq!(
            read_config(temp_dir.path()),
            toml::Value::Table(toml::map::Map::new())
        );
    }

    #[test]
    fn set_default_updates_top_level_provider_selection() {
        let temp_dir = TempDir::new().expect("temp dir");
        let manager = manager_for_temp_dir(temp_dir.path());

        manager
            .connect(ConnectProviderRequest {
                target: ProviderConnectTarget::Curated {
                    lookup: "deepseek".to_string(),
                },
                wire_api: None,
                base_url_override: None,
                default_model: None,
                set_as_default: false,
                secret: None,
            })
            .expect("connect provider");

        manager
            .set_default("deepseek", Some("deepseek-chat".to_string()))
            .expect("set default provider");

        let actual = read_config(temp_dir.path());
        assert_eq!(
            actual.get("model_provider").and_then(TomlValue::as_str),
            Some("deepseek")
        );
        assert_eq!(
            actual.get("model").and_then(TomlValue::as_str),
            Some("deepseek-chat")
        );
    }

    fn manager_for_temp_dir(path: &Path) -> ProviderConnectionManager {
        let codex_home =
            AbsolutePathBuf::from_absolute_path(path.to_path_buf()).expect("absolute temp dir");
        ProviderConnectionManager::from_codex_home(codex_home)
    }

    fn read_config(codex_home: &Path) -> TomlValue {
        let raw = fs::read_to_string(codex_home.join(CONFIG_TOML_FILE)).expect("read config TOML");
        toml::from_str(&raw).expect("parse config TOML")
    }

    use std::fs;
    use std::path::Path;
}
