use codex_utils_absolute_path::AbsolutePathBuf;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use ts_rs::TS;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum ProviderAuthKind {
    ManagedOpenAi,
    ApiKey,
    Aws,
    None,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub enum ProviderWireApi {
    Responses,
    AnthropicMessages,
    OpenAiChatCompletions,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderEndpoint {
    #[serde(rename = "wireApi")]
    #[ts(rename = "wireApi")]
    pub wire_api: ProviderWireApi,
    pub base_url: Option<String>,
    pub supports_websockets: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderSummary {
    pub id: String,
    pub display_name: String,
    pub auth_kind: ProviderAuthKind,
    pub supported_wire_apis: Vec<ProviderWireApi>,
    pub default_base_url: Option<String>,
    pub is_configured: bool,
    pub is_default: bool,
    pub has_stored_secret: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderDetails {
    pub id: String,
    pub display_name: String,
    pub aliases: Vec<String>,
    pub auth_kind: ProviderAuthKind,
    pub env_key: Option<String>,
    pub env_key_instructions: Option<String>,
    pub endpoints: Vec<ProviderEndpoint>,
    pub is_configured: bool,
    pub is_default: bool,
    pub default_model: Option<String>,
    pub has_stored_secret: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderListParams {
    #[ts(optional = nullable)]
    pub cursor: Option<String>,
    #[ts(optional = nullable)]
    pub limit: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderListResponse {
    pub data: Vec<ProviderSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderReadParams {
    pub provider_id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderReadResponse {
    pub provider: ProviderDetails,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(tag = "type")]
#[ts(export_to = "v2/")]
pub enum ProviderCustomAuth {
    #[serde(rename_all = "camelCase")]
    #[ts(rename_all = "camelCase")]
    ApiKey {
        env_key: Option<String>,
        env_key_instructions: Option<String>,
    },
    None,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(tag = "type")]
#[ts(export_to = "v2/")]
pub enum ProviderConnectTarget {
    #[serde(rename_all = "camelCase")]
    #[ts(rename_all = "camelCase")]
    Curated { lookup: String },
    #[serde(rename_all = "camelCase")]
    #[ts(rename_all = "camelCase")]
    Custom {
        provider_id: String,
        display_name: String,
        auth: ProviderCustomAuth,
        endpoints: Vec<ProviderEndpoint>,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(tag = "type")]
#[ts(export_to = "v2/")]
pub enum ProviderSecretInput {
    #[serde(rename_all = "camelCase")]
    #[ts(rename_all = "camelCase")]
    ApiKey { value: String },
    #[serde(rename_all = "camelCase")]
    #[ts(rename_all = "camelCase")]
    BearerToken { value: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderConnectParams {
    pub target: ProviderConnectTarget,
    #[ts(optional = nullable)]
    #[serde(rename = "wireApi")]
    #[ts(rename = "wireApi")]
    pub wire_api: Option<ProviderWireApi>,
    #[ts(optional = nullable)]
    pub base_url: Option<String>,
    #[ts(optional = nullable)]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_as_default: bool,
    #[ts(optional = nullable)]
    pub secret: Option<ProviderSecretInput>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderConnectResponse {
    pub provider: ProviderDetails,
    pub config_path: AbsolutePathBuf,
    pub stored_secret: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderDisconnectParams {
    pub provider_id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderDisconnectResponse {
    pub provider_id: String,
    pub config_path: AbsolutePathBuf,
    pub removed_from_config: bool,
    pub removed_secret: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderDefaultSetParams {
    pub provider_id: String,
    #[ts(optional = nullable)]
    pub model: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct ProviderDefaultSetResponse {
    pub provider_id: String,
    pub model: Option<String>,
    pub config_path: AbsolutePathBuf,
}
