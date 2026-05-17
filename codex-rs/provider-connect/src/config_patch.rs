use codex_model_provider_info::ModelProviderInfo;
use thiserror::Error;
use toml::Value as TomlValue;
use toml_edit::DocumentMut;
use toml_edit::InlineTable;
use toml_edit::Item as TomlItem;
use toml_edit::Table as TomlTable;
use toml_edit::Value as TomlEditValue;
use toml_edit::value;

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderConfigPatch {
    pub provider_id: String,
    pub provider_info: ModelProviderInfo,
    pub set_as_default: bool,
    pub default_model: Option<String>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigPatchError {
    #[error("provider config for `{provider_id}` is invalid: {message}")]
    InvalidProviderInfo {
        provider_id: String,
        message: String,
    },

    #[error("failed to serialize {label}: {message}")]
    Serialize {
        label: &'static str,
        message: String,
    },

    #[error("existing config value at `{path}` is not a TOML table")]
    InvalidDocumentShape { path: &'static str },
}

pub fn apply_provider_config_patch(
    document: &mut DocumentMut,
    patch: &ProviderConfigPatch,
) -> Result<(), ConfigPatchError> {
    patch
        .provider_info
        .validate()
        .map_err(|message| ConfigPatchError::InvalidProviderInfo {
            provider_id: patch.provider_id.clone(),
            message,
        })?;

    let root = document.as_table_mut();
    if patch.set_as_default {
        root.insert("model_provider", value(patch.provider_id.clone()));
    }
    if let Some(default_model) = &patch.default_model {
        root.insert("model", value(default_model.clone()));
    }

    if !root.contains_key("model_providers") {
        root.insert("model_providers", TomlItem::Table(new_implicit_table()));
    }

    let model_providers = ensure_table_for_write(
        root.get_mut("model_providers")
            .expect("model_providers should exist after insertion"),
    )
    .ok_or(ConfigPatchError::InvalidDocumentShape {
        path: "model_providers",
    })?;

    model_providers.insert(
        &patch.provider_id,
        model_provider_info_to_item(&patch.provider_info)?,
    );
    Ok(())
}

fn model_provider_info_to_item(
    provider_info: &ModelProviderInfo,
) -> Result<TomlItem, ConfigPatchError> {
    let value =
        toml::Value::try_from(provider_info).map_err(|err| ConfigPatchError::Serialize {
            label: "model provider",
            message: err.to_string(),
        })?;

    toml_value_to_item(&value)
}

fn toml_value_to_item(value: &TomlValue) -> Result<TomlItem, ConfigPatchError> {
    match value {
        TomlValue::Table(table) => {
            let mut table_item = TomlTable::new();
            table_item.set_implicit(false);

            let mut entries: Vec<_> = table.iter().collect();
            entries.sort_by(|(left, _), (right, _)| left.cmp(right));
            for (key, value) in entries {
                table_item.insert(key, toml_value_to_item(value)?);
            }

            Ok(TomlItem::Table(table_item))
        }
        other => Ok(TomlItem::Value(toml_value_to_edit_value(other)?)),
    }
}

fn toml_value_to_edit_value(value: &TomlValue) -> Result<TomlEditValue, ConfigPatchError> {
    match value {
        TomlValue::String(value) => Ok(TomlEditValue::from(value.clone())),
        TomlValue::Integer(value) => Ok(TomlEditValue::from(*value)),
        TomlValue::Float(value) => Ok(TomlEditValue::from(*value)),
        TomlValue::Boolean(value) => Ok(TomlEditValue::from(*value)),
        TomlValue::Datetime(value) => Ok(TomlEditValue::from(*value)),
        TomlValue::Array(values) => {
            let mut array = toml_edit::Array::new();
            for value in values {
                array.push(toml_value_to_edit_value(value)?);
            }
            Ok(TomlEditValue::Array(array))
        }
        TomlValue::Table(table) => {
            let mut inline = InlineTable::new();
            let mut entries: Vec<_> = table.iter().collect();
            entries.sort_by(|(left, _), (right, _)| left.cmp(right));
            for (key, value) in entries {
                inline.insert(key, toml_value_to_edit_value(value)?);
            }
            Ok(TomlEditValue::InlineTable(inline))
        }
    }
}

fn ensure_table_for_write(item: &mut TomlItem) -> Option<&mut TomlTable> {
    match item {
        TomlItem::Table(table) => Some(table),
        TomlItem::Value(_) | TomlItem::None => {
            *item = TomlItem::Table(new_implicit_table());
            item.as_table_mut()
        }
        _ => None,
    }
}

fn new_implicit_table() -> TomlTable {
    let mut table = TomlTable::new();
    table.set_implicit(true);
    table
}

#[cfg(test)]
mod tests {
    use super::ProviderConfigPatch;
    use super::apply_provider_config_patch;
    use crate::resolve_curated_provider;
    use codex_model_provider_info::ModelProviderInfo;
    use pretty_assertions::assert_eq;
    use toml::Value as TomlValue;
    use toml_edit::DocumentMut;

    #[test]
    fn apply_provider_config_patch_writes_selected_provider_and_model() {
        let provider = resolve_curated_provider("deepseek").expect("deepseek provider");
        let provider_info = provider
            .to_model_provider_info(None, None)
            .expect("provider info");
        let patch = ProviderConfigPatch {
            provider_id: "deepseek".to_string(),
            provider_info,
            set_as_default: true,
            default_model: Some("deepseek-reasoner".to_string()),
        };
        let mut document = DocumentMut::new();

        apply_provider_config_patch(&mut document, &patch).expect("apply config patch");

        let actual: TomlValue = toml::from_str(&document.to_string()).expect("parse actual TOML");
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
    fn apply_provider_config_patch_serializes_nested_provider_tables() {
        let patch = ProviderConfigPatch {
            provider_id: "openai-custom".to_string(),
            provider_info: ModelProviderInfo::create_openai_provider(Some(
                "https://example.com/v1".to_string(),
            )),
            set_as_default: false,
            default_model: None,
        };
        let mut document = DocumentMut::new();

        apply_provider_config_patch(&mut document, &patch).expect("apply config patch");

        let actual: TomlValue = toml::from_str(&document.to_string()).expect("parse actual TOML");
        let provider = actual
            .get("model_providers")
            .and_then(TomlValue::as_table)
            .and_then(|providers| providers.get("openai-custom"))
            .and_then(TomlValue::as_table)
            .expect("provider table");

        assert_eq!(
            provider.get("base_url").and_then(TomlValue::as_str),
            Some("https://example.com/v1")
        );
        assert_eq!(
            provider
                .get("http_headers")
                .and_then(TomlValue::as_table)
                .and_then(|headers| headers.get("version"))
                .and_then(TomlValue::as_str),
            Some("0.0.0")
        );
        assert_eq!(
            provider
                .get("env_http_headers")
                .and_then(TomlValue::as_table)
                .and_then(|headers| headers.get("OpenAI-Project"))
                .and_then(TomlValue::as_str),
            Some("OPENAI_PROJECT")
        );
        assert_eq!(
            provider
                .get("requires_openai_auth")
                .and_then(TomlValue::as_bool),
            Some(true)
        );
    }
}
