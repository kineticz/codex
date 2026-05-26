use crate::CompatToolDescriptor;
use crate::CompatToolIndex;
use crate::CompatToolKind;
use codex_api::ApiError;
use codex_api::ResponseEvent;
use codex_api::ResponseStream;
use codex_api::SseTelemetry;
use codex_client::ByteStream;
use codex_client::StreamResponse;
use codex_model_provider_info::WireApi;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ReasoningItemContent;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::TokenUsage;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio::time::timeout;
use tracing::debug;
use tracing::trace;

const REQUEST_ID_HEADER: &str = "x-request-id";

pub fn spawn_compat_stream(
    stream_response: StreamResponse,
    wire_api: WireApi,
    tool_index: CompatToolIndex,
    idle_timeout: Duration,
    telemetry: Option<Arc<dyn SseTelemetry>>,
) -> ResponseStream {
    let upstream_request_id = stream_response
        .headers
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let (tx_event, rx_event) = mpsc::channel::<Result<ResponseEvent, ApiError>>(1600);
    tokio::spawn(async move {
        match wire_api {
            WireApi::OpenAiChatCompletions => {
                process_chat_completions_sse(
                    stream_response.bytes,
                    tx_event,
                    idle_timeout,
                    telemetry,
                    tool_index,
                )
                .await;
            }
            WireApi::AnthropicMessages => {
                process_anthropic_sse(
                    stream_response.bytes,
                    tx_event,
                    idle_timeout,
                    telemetry,
                    tool_index,
                )
                .await;
            }
            WireApi::Responses => {
                let _ = tx_event
                    .send(Err(ApiError::Stream(
                        "responses wire api should not use provider compat stream".to_string(),
                    )))
                    .await;
            }
        }
    });

    ResponseStream {
        rx_event,
        upstream_request_id,
    }
}

async fn process_chat_completions_sse(
    stream: ByteStream,
    tx_event: mpsc::Sender<Result<ResponseEvent, ApiError>>,
    idle_timeout: Duration,
    telemetry: Option<Arc<dyn SseTelemetry>>,
    tool_index: CompatToolIndex,
) {
    let mut stream = stream.eventsource();
    let mut state = ChatState::default();

    loop {
        let start = Instant::now();
        let response = timeout(idle_timeout, stream.next()).await;
        if let Some(telemetry) = telemetry.as_ref() {
            telemetry.on_sse_poll(&response, start.elapsed());
        }

        let sse = match response {
            Ok(Some(Ok(sse))) => sse,
            Ok(Some(Err(err))) => {
                let _ = tx_event.send(Err(ApiError::Stream(err.to_string()))).await;
                return;
            }
            Ok(None) => {
                if state.completed {
                    return;
                }
                let _ = tx_event
                    .send(Err(ApiError::Stream(
                        "chat completions stream closed before completion".to_string(),
                    )))
                    .await;
                return;
            }
            Err(_) => {
                let _ = tx_event
                    .send(Err(ApiError::Stream(
                        "idle timeout waiting for chat completions SSE".to_string(),
                    )))
                    .await;
                return;
            }
        };

        if sse.data == "[DONE]" {
            finalize_chat_state(&mut state, &tx_event, &tool_index).await;
            return;
        }

        let chunk: ChatCompletionChunk = match serde_json::from_str(&sse.data) {
            Ok(chunk) => chunk,
            Err(err) => {
                debug!("failed to parse chat completions chunk: {err}");
                continue;
            }
        };
        trace!("chat completions SSE event: {}", sse.data);

        if !state.created_sent {
            if tx_event.send(Ok(ResponseEvent::Created)).await.is_err() {
                return;
            }
            state.created_sent = true;
        }

        if state.response_id.is_none() {
            state.response_id = Some(chunk.id.clone());
        }
        if let Some(model) = chunk.model.clone()
            && state.server_model.as_deref() != Some(model.as_str())
        {
            if tx_event
                .send(Ok(ResponseEvent::ServerModel(model.clone())))
                .await
                .is_err()
            {
                return;
            }
            state.server_model = Some(model);
        }
        if let Some(usage) = chunk.usage {
            state.usage = Some(usage.into());
        }

        for choice in chunk.choices {
            if let Some(reasoning) = choice.delta.reasoning_content {
                if !state.reasoning_started {
                    if !state.text_started {
                        if tx_event
                            .send(Ok(
                                ResponseEvent::OutputItemAdded(empty_assistant_message()),
                            ))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        state.text_started = true;
                    }
                    state.reasoning_started = true;
                    state.reasoning_content_index = 0;
                }
                state.reasoning_text.push_str(&reasoning);
                if tx_event
                    .send(Ok(ResponseEvent::ReasoningContentDelta {
                        delta: reasoning,
                        content_index: state.reasoning_content_index,
                    }))
                    .await
                    .is_err()
                {
                    return;
                }
            }

            if let Some(content) = choice.delta.content {
                if !state.text_started {
                    if tx_event
                        .send(Ok(
                            ResponseEvent::OutputItemAdded(empty_assistant_message()),
                        ))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    state.text_started = true;
                }
                state.text.push_str(&content);
                if tx_event
                    .send(Ok(ResponseEvent::OutputTextDelta(content)))
                    .await
                    .is_err()
                {
                    return;
                }
            }

            for tool_call in choice.delta.tool_calls {
                let entry = state
                    .tool_calls
                    .entry(tool_call.index)
                    .or_insert_with(|| ChatToolCallState::new(tool_call.index));

                if let Some(id) = tool_call.id {
                    entry.call_id = id;
                }
                if let Some(function) = tool_call.function {
                    if let Some(name) = function.name {
                        entry.wire_name = name;
                    }
                    if !entry.added_sent && !entry.wire_name.is_empty() {
                        if tx_event
                            .send(Ok(ResponseEvent::OutputItemAdded(
                                build_tool_response_item(
                                    &tool_index,
                                    entry.descriptor(&tool_index),
                                    &entry.call_id,
                                    "",
                                ),
                            )))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        entry.added_sent = true;
                    }
                    if let Some(arguments) = function.arguments {
                        entry.arguments.push_str(&arguments);
                        if tx_event
                            .send(Ok(ResponseEvent::ToolCallInputDelta {
                                item_id: entry.call_id.clone(),
                                call_id: Some(entry.call_id.clone()),
                                delta: arguments,
                            }))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }

            if choice.finish_reason.is_some() {
                state.finish_reason = choice.finish_reason;
            }
        }
    }
}

async fn finalize_chat_state(
    state: &mut ChatState,
    tx_event: &mpsc::Sender<Result<ResponseEvent, ApiError>>,
    tool_index: &CompatToolIndex,
) {
    if state.completed {
        return;
    }

    if state.reasoning_started && !state.reasoning_text.is_empty() {
        if tx_event
            .send(Ok(ResponseEvent::OutputItemDone(ResponseItem::Reasoning {
                id: String::new(),
                summary: Vec::new(),
                content: Some(vec![ReasoningItemContent::Text {
                    text: state.reasoning_text.clone(),
                }]),
                encrypted_content: None,
            })))
            .await
            .is_err()
        {
            return;
        }
    }

    if state.text_started {
        if tx_event
            .send(Ok(ResponseEvent::OutputItemDone(ResponseItem::Message {
                id: None,
                role: "assistant".to_string(),
                content: vec![ContentItem::OutputText {
                    text: state.text.clone(),
                }],
                phase: None,
            })))
            .await
            .is_err()
        {
            return;
        }
    }

    for tool_call in state.tool_calls.values() {
        if tx_event
            .send(Ok(ResponseEvent::OutputItemDone(build_tool_response_item(
                tool_index,
                tool_call.descriptor(tool_index),
                &tool_call.call_id,
                &tool_call.arguments,
            ))))
            .await
            .is_err()
        {
            return;
        }
    }

    let end_turn = match state.finish_reason.as_deref() {
        Some("stop") => Some(true),
        Some("tool_calls") => Some(false),
        _ => None,
    };

    let _ = tx_event
        .send(Ok(ResponseEvent::Completed {
            response_id: state.response_id.clone().unwrap_or_default(),
            token_usage: state.usage.clone(),
            end_turn,
        }))
        .await;
    state.completed = true;
}

async fn process_anthropic_sse(
    stream: ByteStream,
    tx_event: mpsc::Sender<Result<ResponseEvent, ApiError>>,
    idle_timeout: Duration,
    telemetry: Option<Arc<dyn SseTelemetry>>,
    tool_index: CompatToolIndex,
) {
    let mut stream = stream.eventsource();
    let mut state = AnthropicState::default();

    loop {
        let start = Instant::now();
        let response = timeout(idle_timeout, stream.next()).await;
        if let Some(telemetry) = telemetry.as_ref() {
            telemetry.on_sse_poll(&response, start.elapsed());
        }

        let sse = match response {
            Ok(Some(Ok(sse))) => sse,
            Ok(Some(Err(err))) => {
                let _ = tx_event.send(Err(ApiError::Stream(err.to_string()))).await;
                return;
            }
            Ok(None) => {
                if state.completed {
                    return;
                }
                let _ = tx_event
                    .send(Err(ApiError::Stream(
                        "anthropic stream closed before message_stop".to_string(),
                    )))
                    .await;
                return;
            }
            Err(_) => {
                let _ = tx_event
                    .send(Err(ApiError::Stream(
                        "idle timeout waiting for anthropic SSE".to_string(),
                    )))
                    .await;
                return;
            }
        };

        trace!("anthropic SSE event: {}", sse.data);
        let event: Value = match serde_json::from_str(&sse.data) {
            Ok(event) => event,
            Err(err) => {
                debug!("failed to parse anthropic event: {err}");
                continue;
            }
        };
        let Some(event_type) = event.get("type").and_then(Value::as_str) else {
            continue;
        };

        match event_type {
            "message_start" => {
                if !state.created_sent {
                    if tx_event.send(Ok(ResponseEvent::Created)).await.is_err() {
                        return;
                    }
                    state.created_sent = true;
                }
                if let Some(message) = event.get("message") {
                    state.response_id = message
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if let Some(model) = message.get("model").and_then(Value::as_str) {
                        if tx_event
                            .send(Ok(ResponseEvent::ServerModel(model.to_string())))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    state.input_tokens = message
                        .get("usage")
                        .and_then(|usage| usage.get("input_tokens"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    state.output_tokens = message
                        .get("usage")
                        .and_then(|usage| usage.get("output_tokens"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                }
            }
            "content_block_start" => {
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
                if let Some(block) = event.get("content_block") {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            state.text_blocks.entry(index).or_default();
                        }
                        Some("thinking") => {
                            if !state.thinking_item_sent {
                                if tx_event
                                    .send(Ok(ResponseEvent::OutputItemAdded(
                                        empty_assistant_message(),
                                    )))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                state.thinking_item_sent = true;
                            }
                            state
                                .thinking_blocks
                                .insert(index, AnthropicThinkingState::default());
                        }
                        Some("redacted_thinking") => {
                            if !state.thinking_item_sent {
                                if tx_event
                                    .send(Ok(ResponseEvent::OutputItemAdded(
                                        empty_assistant_message(),
                                    )))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                state.thinking_item_sent = true;
                            }
                            let data = block
                                .get("data")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            state.thinking_blocks.insert(
                                index,
                                AnthropicThinkingState {
                                    redacted_data: Some(data),
                                    ..AnthropicThinkingState::default()
                                },
                            );
                        }
                        Some("tool_use") => {
                            let call_id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("tool-use")
                                .to_string();
                            let wire_name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let initial_input = block.get("input").cloned();
                            state.tool_blocks.insert(
                                index,
                                AnthropicToolState {
                                    call_id: call_id.clone(),
                                    wire_name,
                                    input_json: String::new(),
                                    initial_input,
                                    added_sent: false,
                                },
                            );
                            if let Some(tool) = state.tool_blocks.get_mut(&index) {
                                if tx_event
                                    .send(Ok(ResponseEvent::OutputItemAdded(
                                        build_tool_response_item(
                                            &tool_index,
                                            tool.descriptor(&tool_index),
                                            &tool.call_id,
                                            "",
                                        ),
                                    )))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                tool.added_sent = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            "content_block_delta" => {
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
                if let Some(delta) = event.get("delta") {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => {
                            let text = delta
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let block = state.text_blocks.entry(index).or_default();
                            if !block.added_sent {
                                if tx_event
                                    .send(Ok(ResponseEvent::OutputItemAdded(
                                        empty_assistant_message(),
                                    )))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                block.added_sent = true;
                            }
                            block.text.push_str(&text);
                            if tx_event
                                .send(Ok(ResponseEvent::OutputTextDelta(text)))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        Some("thinking_delta") => {
                            let thinking = delta
                                .get("thinking")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            if let Some(block) = state.thinking_blocks.get_mut(&index) {
                                block.text.push_str(&thinking);
                                if tx_event
                                    .send(Ok(ResponseEvent::ReasoningContentDelta {
                                        delta: thinking,
                                        content_index: index as i64,
                                    }))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                        Some("signature_delta") => {
                            let signature = delta
                                .get("signature")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            if let Some(block) = state.thinking_blocks.get_mut(&index) {
                                block.signature.push_str(signature);
                            }
                        }
                        Some("input_json_delta") => {
                            let partial = delta
                                .get("partial_json")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            if let Some(tool) = state.tool_blocks.get_mut(&index) {
                                tool.input_json.push_str(&partial);
                                if tx_event
                                    .send(Ok(ResponseEvent::ToolCallInputDelta {
                                        item_id: tool.call_id.clone(),
                                        call_id: Some(tool.call_id.clone()),
                                        delta: partial,
                                    }))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(delta) = event.get("delta") {
                    state.stop_reason = delta
                        .get("stop_reason")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                if let Some(usage) = event.get("usage") {
                    state.output_tokens = usage
                        .get("output_tokens")
                        .and_then(Value::as_i64)
                        .unwrap_or(state.output_tokens);
                }
            }
            "message_stop" => {
                finalize_anthropic_state(&mut state, &tx_event, &tool_index).await;
                return;
            }
            "error" => {
                let message = event
                    .get("error")
                    .and_then(|error| error.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("anthropic stream error")
                    .to_string();
                let _ = tx_event
                    .send(Err(ApiError::InvalidRequest { message }))
                    .await;
                return;
            }
            _ => {}
        }
    }
}

async fn finalize_anthropic_state(
    state: &mut AnthropicState,
    tx_event: &mpsc::Sender<Result<ResponseEvent, ApiError>>,
    tool_index: &CompatToolIndex,
) {
    if state.completed {
        return;
    }

    for block in state.thinking_blocks.values() {
        let content = if block.text.is_empty() {
            None
        } else {
            Some(vec![ReasoningItemContent::Text {
                text: block.text.clone(),
            }])
        };
        let encrypted_content = encode_anthropic_thinking_envelope(
            block.signature.as_str(),
            block.redacted_data.as_deref(),
        );
        if content.is_none() && encrypted_content.is_none() {
            continue;
        }
        if tx_event
            .send(Ok(ResponseEvent::OutputItemDone(ResponseItem::Reasoning {
                id: String::new(),
                summary: Vec::new(),
                content,
                encrypted_content,
            })))
            .await
            .is_err()
        {
            return;
        }
    }

    for block in state.text_blocks.values() {
        if tx_event
            .send(Ok(ResponseEvent::OutputItemDone(ResponseItem::Message {
                id: None,
                role: "assistant".to_string(),
                content: vec![ContentItem::OutputText {
                    text: block.text.clone(),
                }],
                phase: None,
            })))
            .await
            .is_err()
        {
            return;
        }
    }

    for tool in state.tool_blocks.values() {
        let arguments = if !tool.input_json.is_empty() {
            tool.input_json.clone()
        } else {
            tool.initial_input
                .clone()
                .unwrap_or_else(|| Value::Object(serde_json::Map::new()))
                .to_string()
        };
        if tx_event
            .send(Ok(ResponseEvent::OutputItemDone(build_tool_response_item(
                tool_index,
                tool.descriptor(tool_index),
                &tool.call_id,
                &arguments,
            ))))
            .await
            .is_err()
        {
            return;
        }
    }

    let token_usage = Some(TokenUsage {
        input_tokens: state.input_tokens,
        cached_input_tokens: 0,
        output_tokens: state.output_tokens,
        reasoning_output_tokens: 0,
        total_tokens: state.input_tokens + state.output_tokens,
    });
    let end_turn = match state.stop_reason.as_deref() {
        Some("end_turn") | Some("stop_sequence") => Some(true),
        Some("tool_use") => Some(false),
        _ => None,
    };
    let _ = tx_event
        .send(Ok(ResponseEvent::Completed {
            response_id: state.response_id.clone().unwrap_or_default(),
            token_usage,
            end_turn,
        }))
        .await;
    state.completed = true;
}

fn empty_assistant_message() -> ResponseItem {
    ResponseItem::Message {
        id: None,
        role: "assistant".to_string(),
        content: vec![ContentItem::OutputText {
            text: String::new(),
        }],
        phase: None,
    }
}

fn build_tool_response_item(
    _tool_index: &CompatToolIndex,
    descriptor: Option<&CompatToolDescriptor>,
    call_id: &str,
    arguments: &str,
) -> ResponseItem {
    match descriptor.map(|descriptor| &descriptor.kind) {
        Some(CompatToolKind::Custom) => ResponseItem::CustomToolCall {
            id: None,
            status: None,
            call_id: call_id.to_string(),
            name: descriptor.expect("descriptor").name.clone(),
            input: custom_tool_input(arguments),
        },
        Some(CompatToolKind::ToolSearch) => ResponseItem::ToolSearchCall {
            id: None,
            call_id: Some(call_id.to_string()),
            status: None,
            execution: descriptor
                .and_then(|descriptor| descriptor.tool_search_execution.clone())
                .unwrap_or_else(|| "client".to_string()),
            arguments: parse_arguments_value(arguments),
        },
        _ => ResponseItem::FunctionCall {
            id: None,
            name: descriptor
                .map(|descriptor| descriptor.name.clone())
                .unwrap_or_default(),
            namespace: descriptor.and_then(|descriptor| descriptor.namespace.clone()),
            arguments: arguments.to_string(),
            call_id: call_id.to_string(),
        },
    }
}

fn custom_tool_input(arguments: &str) -> String {
    match serde_json::from_str::<Value>(arguments) {
        Ok(Value::Object(object)) => object
            .get("input")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| arguments.to_string()),
        _ => arguments.to_string(),
    }
}

fn parse_arguments_value(arguments: &str) -> Value {
    serde_json::from_str(arguments).unwrap_or_else(|_| Value::String(arguments.to_string()))
}

/// Encode the Anthropic-specific `thinking` block metadata (signature and/or
/// redacted data) into a JSON envelope stored in `ResponseItem::Reasoning`'s
/// `encrypted_content`. We round-trip the same envelope back into a `thinking`
/// or `redacted_thinking` content block on the next request. Returns `None`
/// when there is nothing provider-specific to round-trip.
pub(crate) fn encode_anthropic_thinking_envelope(
    signature: &str,
    redacted_data: Option<&str>,
) -> Option<String> {
    let mut envelope = serde_json::Map::new();
    if !signature.is_empty() {
        envelope.insert(
            "signature".to_string(),
            Value::String(signature.to_string()),
        );
    }
    if let Some(data) = redacted_data
        && !data.is_empty()
    {
        envelope.insert("redacted_data".to_string(), Value::String(data.to_string()));
    }
    if envelope.is_empty() {
        return None;
    }
    let outer = serde_json::Map::from_iter([(
        ANTHROPIC_THINKING_ENVELOPE_KEY.to_string(),
        Value::Object(envelope),
    )]);
    Some(Value::Object(outer).to_string())
}

pub(crate) const ANTHROPIC_THINKING_ENVELOPE_KEY: &str = "anthropic_thinking";

#[derive(Default)]
struct ChatState {
    created_sent: bool,
    completed: bool,
    response_id: Option<String>,
    server_model: Option<String>,
    text: String,
    text_started: bool,
    reasoning_started: bool,
    reasoning_text: String,
    reasoning_content_index: i64,
    tool_calls: BTreeMap<u64, ChatToolCallState>,
    usage: Option<TokenUsage>,
    finish_reason: Option<String>,
}

struct ChatToolCallState {
    call_id: String,
    wire_name: String,
    arguments: String,
    added_sent: bool,
}

impl ChatToolCallState {
    fn new(index: u64) -> Self {
        Self {
            call_id: format!("chat-tool-call-{index}"),
            wire_name: String::new(),
            arguments: String::new(),
            added_sent: false,
        }
    }

    fn descriptor<'a>(&self, tool_index: &'a CompatToolIndex) -> Option<&'a CompatToolDescriptor> {
        tool_index.descriptor(&self.wire_name)
    }
}

#[derive(Default)]
struct AnthropicState {
    created_sent: bool,
    completed: bool,
    response_id: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    stop_reason: Option<String>,
    thinking_item_sent: bool,
    text_blocks: BTreeMap<u64, TextBlockState>,
    thinking_blocks: BTreeMap<u64, AnthropicThinkingState>,
    tool_blocks: BTreeMap<u64, AnthropicToolState>,
}

#[derive(Default)]
struct TextBlockState {
    text: String,
    added_sent: bool,
}

#[derive(Default)]
struct AnthropicThinkingState {
    text: String,
    signature: String,
    redacted_data: Option<String>,
}

struct AnthropicToolState {
    call_id: String,
    wire_name: String,
    input_json: String,
    initial_input: Option<Value>,
    added_sent: bool,
}

impl AnthropicToolState {
    fn descriptor<'a>(&self, tool_index: &'a CompatToolIndex) -> Option<&'a CompatToolDescriptor> {
        tool_index.descriptor(&self.wire_name)
    }
}

#[derive(Debug, Deserialize)]
struct ChatCompletionChunk {
    id: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<ChatCompletionChoice>,
    #[serde(default)]
    usage: Option<ChatCompletionUsage>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionChoice {
    delta: ChatCompletionDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ChatCompletionDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ChatCompletionToolCallDelta>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionToolCallDelta {
    index: u64,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ChatCompletionFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionUsage {
    prompt_tokens: i64,
    #[serde(default)]
    prompt_tokens_details: Option<ChatCompletionPromptTokensDetails>,
    completion_tokens: i64,
    #[serde(default)]
    completion_tokens_details: Option<ChatCompletionCompletionTokensDetails>,
    total_tokens: i64,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionPromptTokensDetails {
    #[serde(default)]
    cached_tokens: i64,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionCompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: i64,
}

impl From<ChatCompletionUsage> for TokenUsage {
    fn from(value: ChatCompletionUsage) -> Self {
        Self {
            input_tokens: value.prompt_tokens,
            cached_input_tokens: value
                .prompt_tokens_details
                .map(|details| details.cached_tokens)
                .unwrap_or(0),
            output_tokens: value.completion_tokens,
            reasoning_output_tokens: value
                .completion_tokens_details
                .map(|details| details.reasoning_tokens)
                .unwrap_or(0),
            total_tokens: value.total_tokens,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use futures::StreamExt;
    use http::HeaderMap;
    use http::StatusCode;
    use pretty_assertions::assert_eq;

    fn tool_index() -> CompatToolIndex {
        let mut index = CompatToolIndex::default();
        index.insert(CompatToolDescriptor {
            wire_name: "mcp__calendar__lookup".to_string(),
            name: "lookup".to_string(),
            namespace: Some("mcp__calendar__".to_string()),
            kind: CompatToolKind::Function,
            tool_search_execution: None,
        });
        index.insert(CompatToolDescriptor {
            wire_name: "apply_patch".to_string(),
            name: "apply_patch".to_string(),
            namespace: None,
            kind: CompatToolKind::Custom,
            tool_search_execution: None,
        });
        index
    }

    fn stream_response(payload: &str) -> StreamResponse {
        StreamResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            bytes: Box::pin(futures::stream::iter(vec![Ok(Bytes::from(
                payload.to_string(),
            ))])),
        }
    }

    #[tokio::test]
    async fn parses_chat_completions_text_and_tool_calls() {
        let payload = concat!(
            "data: {\"id\":\"chatcmpl-1\",\"model\":\"deepseek-chat\",\"choices\":[{\"delta\":{\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"mcp__calendar__lookup\",\"arguments\":\"{\\\"id\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4,\"total_tokens\":14}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut stream = spawn_compat_stream(
            stream_response(payload),
            WireApi::OpenAiChatCompletions,
            tool_index(),
            Duration::from_secs(1),
            None,
        );

        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.expect("event should parse"));
        }

        assert!(matches!(events[0], ResponseEvent::Created));
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ResponseEvent::OutputTextDelta(_)))
                .count(),
            2
        );
        assert!(events.iter().any(|event| matches!(
            event,
            ResponseEvent::OutputItemDone(ResponseItem::Message { content, .. })
                if content == &vec![ContentItem::OutputText { text: "Hello".to_string() }]
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ResponseEvent::OutputItemDone(ResponseItem::FunctionCall { namespace, name, arguments, call_id, .. })
                if namespace.as_deref() == Some("mcp__calendar__")
                    && name == "lookup"
                    && arguments == "{\"id\":1}"
                    && call_id == "call_1"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ResponseEvent::Completed { response_id, token_usage: Some(token_usage), end_turn: Some(false) }
                if response_id == "chatcmpl-1" && token_usage.total_tokens == 14
        )));
    }

    #[tokio::test]
    async fn parses_anthropic_tool_use_events() {
        let payload = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-3\",\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_2\",\"name\":\"apply_patch\",\"input\":{}}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"input\\\":\\\"*** Begin Patch\\\"}\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":5}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let mut stream = spawn_compat_stream(
            stream_response(payload),
            WireApi::AnthropicMessages,
            tool_index(),
            Duration::from_secs(1),
            None,
        );

        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.expect("event should parse"));
        }

        assert!(matches!(events[0], ResponseEvent::Created));
        assert!(events.iter().any(|event| matches!(
            event,
            ResponseEvent::OutputTextDelta(delta) if delta == "Hi"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ResponseEvent::OutputItemDone(ResponseItem::CustomToolCall { name, input, call_id, .. })
                if name == "apply_patch" && input == "*** Begin Patch" && call_id == "call_2"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ResponseEvent::Completed { response_id, token_usage: Some(token_usage), end_turn: Some(false) }
                if response_id == "msg_1" && token_usage.total_tokens == 17
        )));
    }

    #[tokio::test]
    async fn parses_anthropic_thinking_block_with_signature() {
        let payload = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_t\",\"model\":\"claude-3-7\",\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"deliberating\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-xyz\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Done\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let mut stream = spawn_compat_stream(
            stream_response(payload),
            WireApi::AnthropicMessages,
            tool_index(),
            Duration::from_secs(1),
            None,
        );

        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.expect("event should parse"));
        }

        let expected_envelope =
            encode_anthropic_thinking_envelope("sig-xyz", None).expect("envelope should encode");
        let reasoning = events
            .iter()
            .find_map(|event| match event {
                ResponseEvent::OutputItemDone(ResponseItem::Reasoning {
                    content,
                    encrypted_content,
                    ..
                }) => Some((content.clone(), encrypted_content.clone())),
                _ => None,
            })
            .expect("reasoning item should be emitted");
        assert_eq!(
            reasoning,
            (
                Some(vec![ReasoningItemContent::Text {
                    text: "deliberating".to_string(),
                }]),
                Some(expected_envelope),
            )
        );
    }

    #[test]
    fn custom_tool_input_prefers_input_property() {
        assert_eq!(
            custom_tool_input("{\"input\":\"patch\"}"),
            "patch".to_string()
        );
        assert_eq!(custom_tool_input("raw"), "raw".to_string());
    }
}
