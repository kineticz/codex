use std::time::Duration;

use anyhow::Result;
use app_test_support::McpProcess;
use app_test_support::to_response;
use codex_app_server_protocol::JSONRPCResponse;
use codex_app_server_protocol::ProviderConnectParams;
use codex_app_server_protocol::ProviderConnectResponse;
use codex_app_server_protocol::ProviderConnectTarget;
use codex_app_server_protocol::ProviderCustomAuth;
use codex_app_server_protocol::ProviderDefaultSetParams;
use codex_app_server_protocol::ProviderDefaultSetResponse;
use codex_app_server_protocol::ProviderDisconnectParams;
use codex_app_server_protocol::ProviderDisconnectResponse;
use codex_app_server_protocol::ProviderEndpoint;
use codex_app_server_protocol::ProviderListParams;
use codex_app_server_protocol::ProviderListResponse;
use codex_app_server_protocol::ProviderReadParams;
use codex_app_server_protocol::ProviderReadResponse;
use codex_app_server_protocol::ProviderSecretInput;
use codex_app_server_protocol::ProviderWireApi;
use codex_app_server_protocol::RequestId;
use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::time::timeout;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn provider_list_includes_curated_and_active_provider_state() -> Result<()> {
    let codex_home = TempDir::new()?;
    let mut mcp = McpProcess::new(codex_home.path()).await?;
    timeout(DEFAULT_TIMEOUT, mcp.initialize()).await??;

    let request_id = mcp
        .send_provider_list_request(ProviderListParams {
            cursor: None,
            limit: Some(100),
        })
        .await?;
    let response: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(request_id)),
    )
    .await??;
    let received: ProviderListResponse = to_response(response)?;

    assert!(
        received
            .data
            .iter()
            .any(|provider| provider.id == "openai" && provider.is_default)
    );
    assert!(
        received
            .data
            .iter()
            .any(|provider| provider.id == "deepseek")
    );
    Ok(())
}

#[tokio::test]
async fn provider_connect_read_default_set_and_disconnect_roundtrip() -> Result<()> {
    let codex_home = TempDir::new()?;
    let mut mcp = McpProcess::new(codex_home.path()).await?;
    timeout(DEFAULT_TIMEOUT, mcp.initialize()).await??;

    let connect_request_id = mcp
        .send_provider_connect_request(ProviderConnectParams {
            target: ProviderConnectTarget::Curated {
                lookup: "deepseek".to_string(),
            },
            wire_api: None,
            base_url: None,
            default_model: Some("deepseek-reasoner".to_string()),
            set_as_default: true,
            secret: Some(ProviderSecretInput::ApiKey {
                value: "secret-key".to_string(),
            }),
        })
        .await?;
    let connect_response: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(connect_request_id)),
    )
    .await??;
    let connect: ProviderConnectResponse = to_response(connect_response)?;

    assert_eq!(connect.provider.id, "deepseek");
    assert_eq!(connect.provider.is_default, true);
    assert_eq!(connect.provider.has_stored_secret, true);

    let read_request_id = mcp
        .send_provider_read_request(ProviderReadParams {
            provider_id: "deepseek".to_string(),
        })
        .await?;
    let read_response: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(read_request_id)),
    )
    .await??;
    let read: ProviderReadResponse = to_response(read_response)?;

    assert_eq!(
        read.provider.default_model,
        Some("deepseek-reasoner".to_string())
    );
    assert_eq!(
        read.provider
            .endpoints
            .iter()
            .map(|endpoint| endpoint.wire_api)
            .collect::<Vec<_>>(),
        vec![
            ProviderWireApi::AnthropicMessages,
            ProviderWireApi::OpenAiChatCompletions,
        ]
    );

    let default_set_request_id = mcp
        .send_provider_default_set_request(ProviderDefaultSetParams {
            provider_id: "deepseek".to_string(),
            model: Some("deepseek-chat".to_string()),
        })
        .await?;
    let default_set_response: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(default_set_request_id)),
    )
    .await??;
    let default_set: ProviderDefaultSetResponse = to_response(default_set_response)?;
    assert_eq!(default_set.provider_id, "deepseek");
    assert_eq!(default_set.model, Some("deepseek-chat".to_string()));

    let disconnect_request_id = mcp
        .send_provider_disconnect_request(ProviderDisconnectParams {
            provider_id: "deepseek".to_string(),
        })
        .await?;
    let disconnect_response: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(disconnect_request_id)),
    )
    .await??;
    let disconnect: ProviderDisconnectResponse = to_response(disconnect_response)?;

    assert_eq!(disconnect.provider_id, "deepseek");
    assert_eq!(disconnect.removed_from_config, true);
    assert_eq!(disconnect.removed_secret, true);
    Ok(())
}

#[tokio::test]
async fn provider_connect_supports_custom_provider_definitions() -> Result<()> {
    let codex_home = TempDir::new()?;
    let mut mcp = McpProcess::new(codex_home.path()).await?;
    timeout(DEFAULT_TIMEOUT, mcp.initialize()).await??;

    let request_id = mcp
        .send_provider_connect_request(ProviderConnectParams {
            target: ProviderConnectTarget::Custom {
                provider_id: "glm-edge".to_string(),
                display_name: "GLM Edge".to_string(),
                auth: ProviderCustomAuth::ApiKey {
                    env_key: None,
                    env_key_instructions: None,
                },
                endpoints: vec![
                    ProviderEndpoint {
                        wire_api: ProviderWireApi::OpenAiChatCompletions,
                        base_url: Some("https://glm.example/openai/v1".to_string()),
                        supports_websockets: false,
                    },
                    ProviderEndpoint {
                        wire_api: ProviderWireApi::AnthropicMessages,
                        base_url: Some("https://glm.example/anthropic/v1".to_string()),
                        supports_websockets: false,
                    },
                ],
            },
            wire_api: None,
            base_url: None,
            default_model: Some("glm-5.1".to_string()),
            set_as_default: true,
            secret: None,
        })
        .await?;
    let response: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(request_id)),
    )
    .await??;
    let received: ProviderConnectResponse = to_response(response)?;

    assert_eq!(received.provider.id, "glm-edge");
    assert_eq!(
        received.provider.endpoints[0].wire_api,
        ProviderWireApi::AnthropicMessages
    );
    assert_eq!(received.provider.default_model, Some("glm-5.1".to_string()));
    Ok(())
}
