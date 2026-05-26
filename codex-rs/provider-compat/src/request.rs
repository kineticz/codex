use codex_api::ApiError;
use codex_api::OpenAiVerbosity;
use codex_api::ResponsesApiRequest;
use codex_model_provider_info::WireApi;
use codex_protocol::models::ContentItem;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::ReasoningItemContent;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_protocol::models::ResponseItem;
use serde_json::Map;
use serde_json::Value;
use std::collections::HashMap;

const ANTHROPIC_MESSAGES_PATH: &str = "messages";
const OPENAI_CHAT_COMPLETIONS_PATH: &str = "chat/completions";
const DEFAULT_ANTHROPIC_MAX_TOKENS: u32 = 8_192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompatToolKind {
    Function,
    Custom,
    ToolSearch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatToolDescriptor {
    pub wire_name: String,
    pub name: String,
    pub namespace: Option<String>,
    pub kind: CompatToolKind,
    pub tool_search_execution: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatToolIndex {
    by_wire_name: HashMap<String, CompatToolDescriptor>,
}

impl CompatToolIndex {
    pub fn descriptor(&self, wire_name: &str) -> Option<&CompatToolDescriptor> {
        self.by_wire_name.get(wire_name)
    }

    pub(crate) fn insert(&mut self, descriptor: CompatToolDescriptor) {
        self.by_wire_name
            .insert(descriptor.wire_name.clone(), descriptor);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConvertedCompatRequest {
    pub path: &'static str,
    pub body: Value,
    pub tool_index: CompatToolIndex,
}

pub fn convert_request(
    wire_api: WireApi,
    request: &ResponsesApiRequest,
) -> Result<ConvertedCompatRequest, ApiError> {
    match wire_api {
        WireApi::AnthropicMessages => convert_anthropic_request(request),
        WireApi::OpenAiChatCompletions => convert_chat_completions_request(request),
        WireApi::Responses => Err(ApiError::InvalidRequest {
            message: "provider compat only supports anthropic-messages and openai-chat-completions"
                .to_string(),
        }),
    }
}

fn convert_chat_completions_request(
    request: &ResponsesApiRequest,
) -> Result<ConvertedCompatRequest, ApiError> {
    let mut tool_index = CompatToolIndex::default();
    let tools = convert_tools_for_chat_completions(&request.tools, &mut tool_index)?;
    let mut system_text = compat_system_text(request, /*inline_json_schema*/ false);
    let mut messages = Vec::new();

    if !system_text.is_empty() {
        messages.push(Value::Object(Map::from_iter([
            ("role".to_string(), Value::String("system".to_string())),
            (
                "content".to_string(),
                Value::String(std::mem::take(&mut system_text)),
            ),
        ])));
    }

    for item in &request.input {
        append_chat_message(item, &mut messages, &mut system_text);
    }

    if !system_text.is_empty() {
        messages.insert(
            0,
            Value::Object(Map::from_iter([
                ("role".to_string(), Value::String("system".to_string())),
                ("content".to_string(), Value::String(system_text)),
            ])),
        );
    }

    let mut body = Map::from_iter([
        ("model".to_string(), Value::String(request.model.clone())),
        ("messages".to_string(), Value::Array(messages)),
        ("stream".to_string(), Value::Bool(true)),
        (
            "stream_options".to_string(),
            Value::Object(Map::from_iter([(
                "include_usage".to_string(),
                Value::Bool(true),
            )])),
        ),
    ]);

    if !tools.is_empty() && request.tool_choice != "none" {
        body.insert("tools".to_string(), Value::Array(tools));
        body.insert(
            "tool_choice".to_string(),
            chat_completion_tool_choice(&request.tool_choice),
        );
        body.insert(
            "parallel_tool_calls".to_string(),
            Value::Bool(request.parallel_tool_calls),
        );
    }

    if let Some(response_format) = chat_completion_response_format(request) {
        body.insert("response_format".to_string(), response_format);
    }

    Ok(ConvertedCompatRequest {
        path: OPENAI_CHAT_COMPLETIONS_PATH,
        body: Value::Object(body),
        tool_index,
    })
}

fn convert_anthropic_request(
    request: &ResponsesApiRequest,
) -> Result<ConvertedCompatRequest, ApiError> {
    let mut tool_index = CompatToolIndex::default();
    let tools = convert_tools_for_anthropic(&request.tools, &mut tool_index)?;
    let mut system_parts = Vec::new();
    let base_system = compat_system_text(request, /*inline_json_schema*/ true);
    if !base_system.is_empty() {
        system_parts.push(base_system);
    }

    let mut messages = Vec::new();
    for item in &request.input {
        append_anthropic_message(item, &mut messages, &mut system_parts);
    }

    let mut body = Map::from_iter([
        ("model".to_string(), Value::String(request.model.clone())),
        (
            "max_tokens".to_string(),
            Value::Number(DEFAULT_ANTHROPIC_MAX_TOKENS.into()),
        ),
        ("messages".to_string(), Value::Array(messages)),
        ("stream".to_string(), Value::Bool(true)),
    ]);

    if !system_parts.is_empty() {
        body.insert(
            "system".to_string(),
            Value::String(system_parts.join("\n\n")),
        );
    }

    if !tools.is_empty() && request.tool_choice != "none" {
        body.insert("tools".to_string(), Value::Array(tools));
        if let Some(tool_choice) = anthropic_tool_choice(&request.tool_choice) {
            body.insert("tool_choice".to_string(), tool_choice);
        }
    }

    Ok(ConvertedCompatRequest {
        path: ANTHROPIC_MESSAGES_PATH,
        body: Value::Object(body),
        tool_index,
    })
}

fn compat_system_text(request: &ResponsesApiRequest, inline_json_schema: bool) -> String {
    let mut parts = Vec::new();

    if !request.instructions.trim().is_empty() {
        parts.push(request.instructions.trim().to_string());
    }

    if let Some(text) = &request.text {
        if let Some(verbosity) = &text.verbosity {
            parts.push(format!(
                "Preferred response verbosity: {}.",
                match verbosity {
                    OpenAiVerbosity::Low => "low",
                    OpenAiVerbosity::Medium => "medium",
                    OpenAiVerbosity::High => "high",
                }
            ));
        }

        if inline_json_schema && let Some(format) = &text.format {
            let qualifier = if format.strict {
                "Return only JSON that strictly matches this schema"
            } else {
                "Return JSON that matches this schema"
            };
            parts.push(format!(
                "{qualifier}:\n{}",
                serde_json::to_string_pretty(&format.schema)
                    .unwrap_or_else(|_| format.schema.to_string())
            ));
        }
    }

    if let Some(reasoning) = &request.reasoning {
        if let Some(effort) = reasoning.effort {
            parts.push(format!("Reasoning effort preference: {effort}."));
        }
        if let Some(summary) = reasoning.summary {
            parts.push(format!("Reasoning summary preference: {summary}."));
        }
    }

    parts.join("\n\n")
}

fn chat_completion_response_format(request: &ResponsesApiRequest) -> Option<Value> {
    let format = request.text.as_ref()?.format.as_ref()?;
    Some(Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("json_schema".to_string())),
        (
            "json_schema".to_string(),
            Value::Object(Map::from_iter([
                ("name".to_string(), Value::String(format.name.clone())),
                ("strict".to_string(), Value::Bool(format.strict)),
                ("schema".to_string(), format.schema.clone()),
            ])),
        ),
    ])))
}

fn chat_completion_tool_choice(tool_choice: &str) -> Value {
    match tool_choice {
        "auto" | "none" | "required" => Value::String(tool_choice.to_string()),
        _ => Value::String("auto".to_string()),
    }
}

fn anthropic_tool_choice(tool_choice: &str) -> Option<Value> {
    match tool_choice {
        "auto" => Some(Value::Object(Map::from_iter([(
            "type".to_string(),
            Value::String("auto".to_string()),
        )]))),
        "required" => Some(Value::Object(Map::from_iter([(
            "type".to_string(),
            Value::String("any".to_string()),
        )]))),
        "none" => None,
        _ => Some(Value::Object(Map::from_iter([(
            "type".to_string(),
            Value::String("auto".to_string()),
        )]))),
    }
}

fn convert_tools_for_chat_completions(
    tools: &[Value],
    tool_index: &mut CompatToolIndex,
) -> Result<Vec<Value>, ApiError> {
    let descriptors = collect_tool_descriptors(tools, tool_index)?;
    Ok(descriptors
        .into_iter()
        .map(|descriptor| {
            Value::Object(Map::from_iter([
                ("type".to_string(), Value::String("function".to_string())),
                (
                    "function".to_string(),
                    Value::Object(Map::from_iter([
                        ("name".to_string(), Value::String(descriptor.wire_name)),
                        (
                            "description".to_string(),
                            Value::String(descriptor.description),
                        ),
                        ("parameters".to_string(), descriptor.parameters),
                    ])),
                ),
            ]))
        })
        .collect())
}

fn convert_tools_for_anthropic(
    tools: &[Value],
    tool_index: &mut CompatToolIndex,
) -> Result<Vec<Value>, ApiError> {
    let descriptors = collect_tool_descriptors(tools, tool_index)?;
    Ok(descriptors
        .into_iter()
        .map(|descriptor| {
            Value::Object(Map::from_iter([
                ("name".to_string(), Value::String(descriptor.wire_name)),
                (
                    "description".to_string(),
                    Value::String(descriptor.description),
                ),
                ("input_schema".to_string(), descriptor.parameters),
            ]))
        })
        .collect())
}

#[derive(Clone, Debug)]
struct ToolDescriptorPayload {
    wire_name: String,
    description: String,
    parameters: Value,
}

fn collect_tool_descriptors(
    tools: &[Value],
    tool_index: &mut CompatToolIndex,
) -> Result<Vec<ToolDescriptorPayload>, ApiError> {
    let mut descriptors = Vec::new();

    for tool in tools {
        let Some(tool_type) = tool.get("type").and_then(Value::as_str) else {
            continue;
        };

        match tool_type {
            "function" => {
                if let Some(descriptor) = function_tool_descriptor(tool, /*namespace*/ None) {
                    tool_index.insert(CompatToolDescriptor {
                        wire_name: descriptor.wire_name.clone(),
                        name: descriptor.wire_name.clone(),
                        namespace: None,
                        kind: CompatToolKind::Function,
                        tool_search_execution: None,
                    });
                    descriptors.push(descriptor);
                }
            }
            "namespace" => {
                let namespace = tool
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if let Some(children) = tool.get("tools").and_then(Value::as_array) {
                    for child in children {
                        if let Some(descriptor) =
                            function_tool_descriptor(child, Some(namespace.clone()))
                        {
                            let local_name = child
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            tool_index.insert(CompatToolDescriptor {
                                wire_name: descriptor.wire_name.clone(),
                                name: local_name,
                                namespace: Some(namespace.clone()),
                                kind: CompatToolKind::Function,
                                tool_search_execution: None,
                            });
                            descriptors.push(descriptor);
                        }
                    }
                }
            }
            "tool_search" => {
                let wire_name = "tool_search".to_string();
                let description = tool
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let parameters = tool
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(empty_object_schema);
                let execution = tool
                    .get("execution")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                tool_index.insert(CompatToolDescriptor {
                    wire_name: wire_name.clone(),
                    name: wire_name.clone(),
                    namespace: None,
                    kind: CompatToolKind::ToolSearch,
                    tool_search_execution: execution,
                });
                descriptors.push(ToolDescriptorPayload {
                    wire_name,
                    description,
                    parameters,
                });
            }
            "custom" => {
                let Some(name) = tool.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let description = freeform_description(tool);
                tool_index.insert(CompatToolDescriptor {
                    wire_name: name.to_string(),
                    name: name.to_string(),
                    namespace: None,
                    kind: CompatToolKind::Custom,
                    tool_search_execution: None,
                });
                descriptors.push(ToolDescriptorPayload {
                    wire_name: name.to_string(),
                    description,
                    parameters: freeform_input_schema(),
                });
            }
            "image_generation" | "web_search" => {}
            _ => {}
        }
    }

    Ok(descriptors)
}

fn function_tool_descriptor(
    tool: &Value,
    namespace: Option<String>,
) -> Option<ToolDescriptorPayload> {
    let name = tool.get("name")?.as_str()?.to_string();
    let wire_name = match namespace {
        Some(namespace) => format!("{namespace}{name}"),
        None => name,
    };
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let parameters = tool
        .get("parameters")
        .cloned()
        .unwrap_or_else(empty_object_schema);
    Some(ToolDescriptorPayload {
        wire_name,
        description,
        parameters,
    })
}

fn freeform_description(tool: &Value) -> String {
    let base = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let syntax = tool
        .get("format")
        .and_then(|format| format.get("syntax"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let definition = tool
        .get("format")
        .and_then(|format| format.get("definition"))
        .and_then(Value::as_str)
        .unwrap_or_default();

    let mut parts = Vec::new();
    if !base.is_empty() {
        parts.push(base.to_string());
    }
    if !syntax.is_empty() {
        parts.push(format!("Input syntax: {syntax}"));
    }
    if !definition.is_empty() {
        parts.push(definition.to_string());
    }
    parts.join("\n\n")
}

fn freeform_input_schema() -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("object".to_string())),
        (
            "properties".to_string(),
            Value::Object(Map::from_iter([(
                "input".to_string(),
                Value::Object(Map::from_iter([
                    ("type".to_string(), Value::String("string".to_string())),
                    (
                        "description".to_string(),
                        Value::String("Freeform tool input.".to_string()),
                    ),
                ])),
            )])),
        ),
        (
            "required".to_string(),
            Value::Array(vec![Value::String("input".to_string())]),
        ),
        ("additionalProperties".to_string(), Value::Bool(false)),
    ]))
}

fn empty_object_schema() -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("object".to_string())),
        ("properties".to_string(), Value::Object(Map::new())),
    ]))
}

fn append_chat_message(item: &ResponseItem, messages: &mut Vec<Value>, system_text: &mut String) {
    match item {
        ResponseItem::Message { role, content, .. } => match role.as_str() {
            "assistant" | "user" => {
                if let Some(content) = chat_message_content(content) {
                    messages.push(Value::Object(Map::from_iter([
                        ("role".to_string(), Value::String(role.clone())),
                        ("content".to_string(), content),
                    ])));
                }
            }
            _ => {
                let text = content_items_to_plain_text(content);
                if !text.is_empty() {
                    if !system_text.is_empty() {
                        system_text.push_str("\n\n");
                    }
                    system_text.push_str(&text);
                }
            }
        },
        ResponseItem::FunctionCall {
            name,
            namespace,
            arguments,
            call_id,
            ..
        } => {
            messages.push(chat_tool_call_message(
                call_id,
                tool_wire_name(namespace.as_deref(), name),
                arguments.clone(),
            ));
        }
        ResponseItem::CustomToolCall {
            name,
            input,
            call_id,
            ..
        } => {
            let arguments = Value::Object(Map::from_iter([(
                "input".to_string(),
                Value::String(input.clone()),
            )]));
            messages.push(chat_tool_call_message(
                call_id,
                name.clone(),
                arguments.to_string(),
            ));
        }
        ResponseItem::ToolSearchCall {
            call_id: Some(call_id),
            arguments,
            ..
        } => {
            messages.push(chat_tool_call_message(
                call_id,
                "tool_search".to_string(),
                arguments.to_string(),
            ));
        }
        ResponseItem::FunctionCallOutput { call_id, output } => {
            messages.push(chat_tool_output_message(
                call_id,
                function_output_text(output),
            ));
        }
        ResponseItem::CustomToolCallOutput {
            call_id, output, ..
        } => {
            messages.push(chat_tool_output_message(
                call_id,
                function_output_text(output),
            ));
        }
        ResponseItem::ToolSearchOutput { call_id, tools, .. } => {
            let tool_call_id = call_id.clone().unwrap_or_else(|| "tool_search".to_string());
            messages.push(chat_tool_output_message(
                &tool_call_id,
                serde_json::to_string(tools).unwrap_or_else(|_| "[]".to_string()),
            ));
        }
        ResponseItem::Reasoning {
            summary, content, ..
        } => {
            let text = reasoning_to_text(summary, content.as_deref());
            if !text.is_empty() {
                messages.push(Value::Object(Map::from_iter([
                    ("role".to_string(), Value::String("assistant".to_string())),
                    ("content".to_string(), Value::String(text)),
                ])));
            }
        }
        _ => {}
    }
}

fn append_anthropic_message(
    item: &ResponseItem,
    messages: &mut Vec<Value>,
    system_parts: &mut Vec<String>,
) {
    match item {
        ResponseItem::Message { role, content, .. } => match role.as_str() {
            role @ ("assistant" | "user") => {
                let blocks = anthropic_message_content(content);
                for block in blocks {
                    append_block_to_last_role_or_push(messages, role, block);
                }
            }
            _ => {
                let text = content_items_to_plain_text(content);
                if !text.is_empty() {
                    system_parts.push(text);
                }
            }
        },
        ResponseItem::FunctionCall {
            name,
            namespace,
            arguments,
            call_id,
            ..
        } => append_to_last_assistant_or_push(
            messages,
            anthropic_tool_use_block(
                call_id,
                tool_wire_name(namespace.as_deref(), name),
                parse_json_or_string(arguments),
            ),
        ),
        ResponseItem::CustomToolCall {
            name,
            input,
            call_id,
            ..
        } => append_to_last_assistant_or_push(
            messages,
            anthropic_tool_use_block(
                call_id,
                name.clone(),
                Value::Object(Map::from_iter([(
                    "input".to_string(),
                    Value::String(input.clone()),
                )])),
            ),
        ),
        ResponseItem::ToolSearchCall {
            call_id: Some(call_id),
            arguments,
            ..
        } => append_to_last_assistant_or_push(
            messages,
            anthropic_tool_use_block(call_id, "tool_search".to_string(), arguments.clone()),
        ),
        ResponseItem::FunctionCallOutput { call_id, output } => {
            append_tool_result_to_last_user_or_push(
                messages,
                anthropic_tool_result_block(call_id, function_output_text(output)),
            );
        }
        ResponseItem::CustomToolCallOutput {
            call_id, output, ..
        } => {
            append_tool_result_to_last_user_or_push(
                messages,
                anthropic_tool_result_block(call_id, function_output_text(output)),
            );
        }
        ResponseItem::ToolSearchOutput { call_id, tools, .. } => {
            let tool_call_id = call_id.clone().unwrap_or_else(|| "tool_search".to_string());
            append_tool_result_to_last_user_or_push(
                messages,
                anthropic_tool_result_block(
                    &tool_call_id,
                    serde_json::to_string(tools).unwrap_or_else(|_| "[]".to_string()),
                ),
            );
        }
        ResponseItem::Reasoning {
            summary,
            content,
            encrypted_content,
            ..
        } => {
            let text = reasoning_to_text(summary, content.as_deref());
            if let Some(block) =
                anthropic_thinking_block_from_reasoning(&text, encrypted_content.as_deref())
            {
                append_to_last_assistant_or_push(messages, block);
            }
        }
        _ => {}
    }
}

/// Reconstruct the `thinking` / `redacted_thinking` content block to send back
/// to Anthropic from a `ResponseItem::Reasoning`. Returns `None` when we do
/// not have provider-specific metadata (signature or redacted data) to
/// round-trip, in which case the block is omitted entirely. Sending a
/// `thinking` block without its original signature is rejected by Anthropic
/// with "`content[].thinking` in the thinking mode must be passed back".
fn anthropic_thinking_block_from_reasoning(
    text: &str,
    encrypted_content: Option<&str>,
) -> Option<Value> {
    let envelope = encrypted_content
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|value| {
            value
                .get(crate::stream::ANTHROPIC_THINKING_ENVELOPE_KEY)
                .cloned()
        })?;

    if let Some(data) = envelope
        .get("redacted_data")
        .and_then(Value::as_str)
        .filter(|data| !data.is_empty())
    {
        return Some(redacted_thinking_block(data.to_string()));
    }

    let signature = envelope.get("signature").and_then(Value::as_str)?;
    if signature.is_empty() {
        return None;
    }
    Some(thinking_block_with_signature(
        text.to_string(),
        signature.to_string(),
    ))
}

fn chat_tool_call_message(call_id: &str, name: String, arguments: String) -> Value {
    Value::Object(Map::from_iter([
        ("role".to_string(), Value::String("assistant".to_string())),
        (
            "tool_calls".to_string(),
            Value::Array(vec![Value::Object(Map::from_iter([
                ("id".to_string(), Value::String(call_id.to_string())),
                ("type".to_string(), Value::String("function".to_string())),
                (
                    "function".to_string(),
                    Value::Object(Map::from_iter([
                        ("name".to_string(), Value::String(name)),
                        ("arguments".to_string(), Value::String(arguments)),
                    ])),
                ),
            ]))]),
        ),
    ]))
}

fn chat_tool_output_message(call_id: &str, content: String) -> Value {
    Value::Object(Map::from_iter([
        ("role".to_string(), Value::String("tool".to_string())),
        (
            "tool_call_id".to_string(),
            Value::String(call_id.to_string()),
        ),
        ("content".to_string(), Value::String(content)),
    ]))
}

fn anthropic_tool_use_block(call_id: &str, name: String, input: Value) -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("tool_use".to_string())),
        ("id".to_string(), Value::String(call_id.to_string())),
        ("name".to_string(), Value::String(name)),
        ("input".to_string(), input),
    ]))
}

/// Merge a content block into the last assistant message, or create a new one.
/// This ensures thinking blocks and tool_use blocks end up in the same assistant
/// message, which is required by Anthropic-compatible APIs (including DeepSeek).
fn append_to_last_assistant_or_push(messages: &mut Vec<Value>, block: Value) {
    append_block_to_last_role_or_push(messages, "assistant", block);
}

/// Append `block` to the last message in `messages` when that message already
/// has the given `role`; otherwise start a new message with that role.
///
/// Anthropic requires strict role alternation, so consecutive items targeting
/// the same role (e.g. a `Reasoning` followed by an assistant `Message`
/// followed by a `FunctionCall`) must be coalesced into one wire message.
fn append_block_to_last_role_or_push(messages: &mut Vec<Value>, role: &str, block: Value) {
    if let Some(last) = messages.last_mut()
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(content) = last.get_mut("content").and_then(Value::as_array_mut)
    {
        content.push(block);
        return;
    }
    messages.push(Value::Object(Map::from_iter([
        ("role".to_string(), Value::String(role.to_string())),
        ("content".to_string(), Value::Array(vec![block])),
    ])));
}

fn anthropic_tool_result_block(call_id: &str, content: String) -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("tool_result".to_string())),
        (
            "tool_use_id".to_string(),
            Value::String(call_id.to_string()),
        ),
        ("content".to_string(), Value::String(content)),
    ]))
}

/// Append a `tool_result` block to the previous user message when one exists,
/// otherwise start a new user message. Anthropic requires every `tool_use` in
/// an assistant message to be answered by `tool_result` blocks in the single
/// user message that immediately follows, so parallel tool calls must be
/// grouped together. Anthropic also allows mixing `tool_result` and text
/// blocks in the same user message.
fn append_tool_result_to_last_user_or_push(messages: &mut Vec<Value>, block: Value) {
    append_block_to_last_role_or_push(messages, "user", block);
}

fn chat_message_content(content: &[ContentItem]) -> Option<Value> {
    let mut parts = Vec::new();
    let mut text_segments = Vec::new();
    let mut has_image = false;

    for item in content {
        match item {
            ContentItem::InputText { text } | ContentItem::OutputText { text } => {
                text_segments.push(text.clone());
            }
            ContentItem::InputImage { image_url, detail } => {
                has_image = true;
                if !text_segments.is_empty() {
                    parts.push(chat_text_part(text_segments.join("\n")));
                    text_segments.clear();
                }
                parts.push(chat_image_part(
                    image_url.clone(),
                    detail.map(image_detail_string),
                ));
            }
        }
    }

    if !text_segments.is_empty() {
        let text = text_segments.join("\n");
        if has_image {
            parts.push(chat_text_part(text));
        } else {
            return Some(Value::String(text));
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(Value::Array(parts))
    }
}

fn anthropic_message_content(content: &[ContentItem]) -> Vec<Value> {
    let mut blocks = Vec::new();
    for item in content {
        match item {
            ContentItem::InputText { text } | ContentItem::OutputText { text } => {
                if !text.is_empty() {
                    blocks.push(text_block(text.clone()));
                }
            }
            ContentItem::InputImage { image_url, .. } => {
                if let Some(image_block) = anthropic_image_block(image_url) {
                    blocks.push(image_block);
                } else {
                    blocks.push(text_block(
                        "[Image omitted: unsupported image format for anthropic-compatible request]"
                            .to_string(),
                    ));
                }
            }
        }
    }
    blocks
}

fn content_items_to_plain_text(content: &[ContentItem]) -> String {
    content
        .iter()
        .filter_map(|item| match item {
            ContentItem::InputText { text } | ContentItem::OutputText { text } => {
                (!text.is_empty()).then_some(text.as_str())
            }
            ContentItem::InputImage { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn function_output_text(output: &codex_protocol::models::FunctionCallOutputPayload) -> String {
    match &output.body {
        FunctionCallOutputBody::Text(text) => text.clone(),
        FunctionCallOutputBody::ContentItems(content_items) => content_items
            .iter()
            .filter_map(|item| match item {
                codex_protocol::models::FunctionCallOutputContentItem::InputText { text } => {
                    Some(text.as_str())
                }
                codex_protocol::models::FunctionCallOutputContentItem::InputImage { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn reasoning_to_text(
    summary: &[ReasoningItemReasoningSummary],
    content: Option<&[ReasoningItemContent]>,
) -> String {
    let mut parts = summary
        .iter()
        .map(|item| match item {
            ReasoningItemReasoningSummary::SummaryText { text } => text.clone(),
        })
        .collect::<Vec<_>>();

    if let Some(content) = content {
        parts.extend(content.iter().map(|item| match item {
            ReasoningItemContent::ReasoningText { text } | ReasoningItemContent::Text { text } => {
                text.clone()
            }
        }));
    }

    parts.join("\n")
}

fn text_block(text: String) -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("text".to_string())),
        ("text".to_string(), Value::String(text)),
    ]))
}

fn thinking_block_with_signature(text: String, signature: String) -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("thinking".to_string())),
        ("thinking".to_string(), Value::String(text)),
        ("signature".to_string(), Value::String(signature)),
    ]))
}

fn redacted_thinking_block(data: String) -> Value {
    Value::Object(Map::from_iter([
        (
            "type".to_string(),
            Value::String("redacted_thinking".to_string()),
        ),
        ("data".to_string(), Value::String(data)),
    ]))
}

fn chat_text_part(text: String) -> Value {
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("text".to_string())),
        ("text".to_string(), Value::String(text)),
    ]))
}

fn chat_image_part(url: String, detail: Option<String>) -> Value {
    let mut image_url = Map::from_iter([("url".to_string(), Value::String(url))]);
    if let Some(detail) = detail {
        image_url.insert("detail".to_string(), Value::String(detail));
    }
    Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("image_url".to_string())),
        ("image_url".to_string(), Value::Object(image_url)),
    ]))
}

fn anthropic_image_block(image_url: &str) -> Option<Value> {
    let (media_type, data) = parse_base64_data_url(image_url)?;
    Some(Value::Object(Map::from_iter([
        ("type".to_string(), Value::String("image".to_string())),
        (
            "source".to_string(),
            Value::Object(Map::from_iter([
                ("type".to_string(), Value::String("base64".to_string())),
                ("media_type".to_string(), Value::String(media_type)),
                ("data".to_string(), Value::String(data)),
            ])),
        ),
    ])))
}

fn parse_base64_data_url(url: &str) -> Option<(String, String)> {
    let payload = url.strip_prefix("data:")?;
    let (metadata, data) = payload.split_once(',')?;
    let metadata = metadata.strip_suffix(";base64")?;
    Some((metadata.to_string(), data.to_string()))
}

fn image_detail_string(detail: codex_protocol::models::ImageDetail) -> String {
    match detail {
        codex_protocol::models::ImageDetail::High => "high".to_string(),
        codex_protocol::models::ImageDetail::Original => "original".to_string(),
    }
}

fn tool_wire_name(namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{namespace}{name}"),
        None => name.to_string(),
    }
}

fn parse_json_or_string(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_api::Reasoning;
    use codex_api::ResponsesApiRequest;
    use codex_api::create_text_param_for_request;
    use codex_protocol::config_types::ReasoningSummary;
    use codex_protocol::config_types::Verbosity;
    use codex_protocol::models::FunctionCallOutputPayload;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    fn request_with_tools_and_history() -> ResponsesApiRequest {
        ResponsesApiRequest {
            model: "test-model".to_string(),
            instructions: "Base instructions".to_string(),
            input: vec![
                ResponseItem::Message {
                    id: None,
                    role: "user".to_string(),
                    content: vec![ContentItem::InputText {
                        text: "Hello".to_string(),
                    }],
                    phase: None,
                },
                ResponseItem::FunctionCall {
                    id: None,
                    name: "lookup".to_string(),
                    namespace: Some("mcp__calendar__".to_string()),
                    arguments: "{\"id\":1}".to_string(),
                    call_id: "call_1".to_string(),
                },
                ResponseItem::FunctionCallOutput {
                    call_id: "call_1".to_string(),
                    output: FunctionCallOutputPayload::from_text("done".to_string()),
                },
                ResponseItem::CustomToolCall {
                    id: None,
                    status: None,
                    call_id: "call_2".to_string(),
                    name: "apply_patch".to_string(),
                    input: "*** Begin Patch".to_string(),
                },
                ResponseItem::CustomToolCallOutput {
                    call_id: "call_2".to_string(),
                    name: Some("apply_patch".to_string()),
                    output: FunctionCallOutputPayload::from_text("ok".to_string()),
                },
            ],
            tools: vec![
                json!({
                    "type": "namespace",
                    "name": "mcp__calendar__",
                    "description": "Calendar tools",
                    "tools": [{
                        "type": "function",
                        "name": "lookup",
                        "description": "Lookup an event",
                        "parameters": {
                            "type": "object",
                            "properties": {
                                "id": {"type": "integer"}
                            },
                            "required": ["id"],
                            "additionalProperties": false
                        }
                    }]
                }),
                json!({
                    "type": "custom",
                    "name": "apply_patch",
                    "description": "Apply a patch",
                    "format": {
                        "type": "grammar",
                        "syntax": "patch",
                        "definition": "Unified patch text"
                    }
                }),
            ],
            tool_choice: "auto".to_string(),
            parallel_tool_calls: true,
            reasoning: Some(Reasoning {
                effort: None,
                summary: Some(ReasoningSummary::Auto),
            }),
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: create_text_param_for_request(
                Some(Verbosity::High),
                &Some(json!({
                    "type": "object",
                    "properties": {"answer": {"type": "string"}},
                    "required": ["answer"],
                    "additionalProperties": false
                })),
                true,
            ),
            client_metadata: None,
        }
    }

    #[test]
    fn converts_chat_completions_request_with_namespace_and_custom_tools() {
        let converted = convert_request(
            WireApi::OpenAiChatCompletions,
            &request_with_tools_and_history(),
        )
        .expect("chat conversion should succeed");

        assert_eq!(converted.path, OPENAI_CHAT_COMPLETIONS_PATH);
        assert_eq!(
            converted.tool_index.descriptor("mcp__calendar__lookup"),
            Some(&CompatToolDescriptor {
                wire_name: "mcp__calendar__lookup".to_string(),
                name: "lookup".to_string(),
                namespace: Some("mcp__calendar__".to_string()),
                kind: CompatToolKind::Function,
                tool_search_execution: None,
            })
        );
        assert_eq!(
            converted.tool_index.descriptor("apply_patch"),
            Some(&CompatToolDescriptor {
                wire_name: "apply_patch".to_string(),
                name: "apply_patch".to_string(),
                namespace: None,
                kind: CompatToolKind::Custom,
                tool_search_execution: None,
            })
        );

        assert_eq!(
            converted.body,
            json!({
                "model": "test-model",
                "messages": [
                    {
                        "role": "system",
                        "content": "Base instructions\n\nPreferred response verbosity: high.\n\nReasoning summary preference: auto."
                    },
                    {
                        "role": "user",
                        "content": "Hello"
                    },
                    {
                        "role": "assistant",
                        "tool_calls": [{
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": "mcp__calendar__lookup",
                                "arguments": "{\"id\":1}"
                            }
                        }]
                    },
                    {
                        "role": "tool",
                        "tool_call_id": "call_1",
                        "content": "done"
                    },
                    {
                        "role": "assistant",
                        "tool_calls": [{
                            "id": "call_2",
                            "type": "function",
                            "function": {
                                "name": "apply_patch",
                                "arguments": "{\"input\":\"*** Begin Patch\"}"
                            }
                        }]
                    },
                    {
                        "role": "tool",
                        "tool_call_id": "call_2",
                        "content": "ok"
                    }
                ],
                "stream": true,
                "stream_options": {"include_usage": true},
                "tools": [
                    {
                        "type": "function",
                        "function": {
                            "name": "mcp__calendar__lookup",
                            "description": "Lookup an event",
                            "parameters": {
                                "type": "object",
                                "properties": {"id": {"type": "integer"}},
                                "required": ["id"],
                                "additionalProperties": false
                            }
                        }
                    },
                    {
                        "type": "function",
                        "function": {
                            "name": "apply_patch",
                            "description": "Apply a patch\n\nInput syntax: patch\n\nUnified patch text",
                            "parameters": {
                                "type": "object",
                                "properties": {
                                    "input": {
                                        "type": "string",
                                        "description": "Freeform tool input."
                                    }
                                },
                                "required": ["input"],
                                "additionalProperties": false
                            }
                        }
                    }
                ],
                "tool_choice": "auto",
                "parallel_tool_calls": true,
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {
                        "name": "codex_output_schema",
                        "strict": true,
                        "schema": {
                            "type": "object",
                            "properties": {"answer": {"type": "string"}},
                            "required": ["answer"],
                            "additionalProperties": false
                        }
                    }
                }
            })
        );
    }

    #[test]
    fn converts_anthropic_request_with_inline_schema_guidance() {
        let converted = convert_request(
            WireApi::AnthropicMessages,
            &request_with_tools_and_history(),
        )
        .expect("anthropic conversion should succeed");

        assert_eq!(converted.path, ANTHROPIC_MESSAGES_PATH);
        assert_eq!(
            converted.body,
            json!({
                "model": "test-model",
                "max_tokens": 8192,
                "messages": [
                    {
                        "role": "user",
                        "content": [{"type": "text", "text": "Hello"}]
                    },
                    {
                        "role": "assistant",
                        "content": [{
                            "type": "tool_use",
                            "id": "call_1",
                            "name": "mcp__calendar__lookup",
                            "input": {"id": 1}
                        }]
                    },
                    {
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": "call_1",
                            "content": "done"
                        }]
                    },
                    {
                        "role": "assistant",
                        "content": [{
                            "type": "tool_use",
                            "id": "call_2",
                            "name": "apply_patch",
                            "input": {"input": "*** Begin Patch"}
                        }]
                    },
                    {
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": "call_2",
                            "content": "ok"
                        }]
                    }
                ],
                "stream": true,
                "system": "Base instructions\n\nPreferred response verbosity: high.\n\nReturn only JSON that strictly matches this schema:\n{\n  \"additionalProperties\": false,\n  \"properties\": {\n    \"answer\": {\n      \"type\": \"string\"\n    }\n  },\n  \"required\": [\n    \"answer\"\n  ],\n  \"type\": \"object\"\n}\n\nReasoning summary preference: auto.",
                "tools": [
                    {
                        "name": "mcp__calendar__lookup",
                        "description": "Lookup an event",
                        "input_schema": {
                            "type": "object",
                            "properties": {"id": {"type": "integer"}},
                            "required": ["id"],
                            "additionalProperties": false
                        }
                    },
                    {
                        "name": "apply_patch",
                        "description": "Apply a patch\n\nInput syntax: patch\n\nUnified patch text",
                        "input_schema": {
                            "type": "object",
                            "properties": {
                                "input": {
                                    "type": "string",
                                    "description": "Freeform tool input."
                                }
                            },
                            "required": ["input"],
                            "additionalProperties": false
                        }
                    }
                ],
                "tool_choice": {"type": "auto"}
            })
        );
    }

    #[test]
    fn anthropic_groups_parallel_tool_results_into_single_user_message() {
        let request = ResponsesApiRequest {
            model: "claude".to_string(),
            instructions: String::new(),
            input: vec![
                ResponseItem::Message {
                    id: None,
                    role: "user".to_string(),
                    content: vec![ContentItem::InputText {
                        text: "look things up".to_string(),
                    }],
                    phase: None,
                },
                ResponseItem::FunctionCall {
                    id: None,
                    name: "lookup".to_string(),
                    namespace: None,
                    arguments: "{\"id\":1}".to_string(),
                    call_id: "call_a".to_string(),
                },
                ResponseItem::FunctionCall {
                    id: None,
                    name: "lookup".to_string(),
                    namespace: None,
                    arguments: "{\"id\":2}".to_string(),
                    call_id: "call_b".to_string(),
                },
                ResponseItem::FunctionCallOutput {
                    call_id: "call_a".to_string(),
                    output: FunctionCallOutputPayload::from_text("first".to_string()),
                },
                ResponseItem::FunctionCallOutput {
                    call_id: "call_b".to_string(),
                    output: FunctionCallOutputPayload::from_text("second".to_string()),
                },
            ],
            tools: Vec::new(),
            tool_choice: "none".to_string(),
            parallel_tool_calls: true,
            reasoning: None,
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: None,
            client_metadata: None,
        };

        let converted = convert_request(WireApi::AnthropicMessages, &request)
            .expect("anthropic conversion should succeed");

        assert_eq!(
            converted.body,
            json!({
                "model": "claude",
                "max_tokens": 8192,
                "messages": [
                    {
                        "role": "user",
                        "content": [{"type": "text", "text": "look things up"}]
                    },
                    {
                        "role": "assistant",
                        "content": [
                            {
                                "type": "tool_use",
                                "id": "call_a",
                                "name": "lookup",
                                "input": {"id": 1}
                            },
                            {
                                "type": "tool_use",
                                "id": "call_b",
                                "name": "lookup",
                                "input": {"id": 2}
                            }
                        ]
                    },
                    {
                        "role": "user",
                        "content": [
                            {
                                "type": "tool_result",
                                "tool_use_id": "call_a",
                                "content": "first"
                            },
                            {
                                "type": "tool_result",
                                "tool_use_id": "call_b",
                                "content": "second"
                            }
                        ]
                    }
                ],
                "stream": true
            })
        );
    }

    #[test]
    fn anthropic_round_trips_thinking_block_with_signature() {
        let envelope = crate::stream::encode_anthropic_thinking_envelope(
            "sig-abc", /*redacted_data*/ None,
        )
        .expect("envelope should be produced");
        let request = ResponsesApiRequest {
            model: "claude".to_string(),
            instructions: String::new(),
            input: vec![
                ResponseItem::Reasoning {
                    id: String::new(),
                    summary: Vec::new(),
                    content: Some(vec![ReasoningItemContent::Text {
                        text: "deliberating".to_string(),
                    }]),
                    encrypted_content: Some(envelope),
                },
                ResponseItem::FunctionCall {
                    id: None,
                    name: "lookup".to_string(),
                    namespace: None,
                    arguments: "{}".to_string(),
                    call_id: "call_a".to_string(),
                },
                ResponseItem::FunctionCallOutput {
                    call_id: "call_a".to_string(),
                    output: FunctionCallOutputPayload::from_text("ok".to_string()),
                },
            ],
            tools: Vec::new(),
            tool_choice: "none".to_string(),
            parallel_tool_calls: false,
            reasoning: None,
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: None,
            client_metadata: None,
        };

        let converted = convert_request(WireApi::AnthropicMessages, &request)
            .expect("anthropic conversion should succeed");

        assert_eq!(
            converted.body,
            json!({
                "model": "claude",
                "max_tokens": 8192,
                "messages": [
                    {
                        "role": "assistant",
                        "content": [
                            {
                                "type": "thinking",
                                "thinking": "deliberating",
                                "signature": "sig-abc"
                            },
                            {
                                "type": "tool_use",
                                "id": "call_a",
                                "name": "lookup",
                                "input": {}
                            }
                        ]
                    },
                    {
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": "call_a",
                            "content": "ok"
                        }]
                    }
                ],
                "stream": true
            })
        );
    }

    #[test]
    fn anthropic_round_trips_redacted_thinking_block() {
        let envelope = crate::stream::encode_anthropic_thinking_envelope("", Some("opaque-bytes"))
            .expect("envelope should be produced");
        let request = ResponsesApiRequest {
            model: "claude".to_string(),
            instructions: String::new(),
            input: vec![ResponseItem::Reasoning {
                id: String::new(),
                summary: Vec::new(),
                content: None,
                encrypted_content: Some(envelope),
            }],
            tools: Vec::new(),
            tool_choice: "none".to_string(),
            parallel_tool_calls: false,
            reasoning: None,
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: None,
            client_metadata: None,
        };

        let converted = convert_request(WireApi::AnthropicMessages, &request)
            .expect("anthropic conversion should succeed");

        assert_eq!(
            converted.body,
            json!({
                "model": "claude",
                "max_tokens": 8192,
                "messages": [{
                    "role": "assistant",
                    "content": [{
                        "type": "redacted_thinking",
                        "data": "opaque-bytes"
                    }]
                }],
                "stream": true
            })
        );
    }

    #[test]
    fn anthropic_merges_thinking_text_and_tool_use_into_single_assistant_message() {
        let envelope = crate::stream::encode_anthropic_thinking_envelope(
            "sig-merge",
            /*redacted_data*/ None,
        )
        .expect("envelope should be produced");
        let request = ResponsesApiRequest {
            model: "claude".to_string(),
            instructions: String::new(),
            input: vec![
                ResponseItem::Message {
                    id: None,
                    role: "user".to_string(),
                    content: vec![ContentItem::InputText {
                        text: "do work".to_string(),
                    }],
                    phase: None,
                },
                ResponseItem::Reasoning {
                    id: String::new(),
                    summary: Vec::new(),
                    content: Some(vec![ReasoningItemContent::Text {
                        text: "planning".to_string(),
                    }]),
                    encrypted_content: Some(envelope),
                },
                ResponseItem::Message {
                    id: None,
                    role: "assistant".to_string(),
                    content: vec![ContentItem::OutputText {
                        text: "let me look it up".to_string(),
                    }],
                    phase: None,
                },
                ResponseItem::FunctionCall {
                    id: None,
                    name: "lookup".to_string(),
                    namespace: None,
                    arguments: "{}".to_string(),
                    call_id: "call_a".to_string(),
                },
                ResponseItem::FunctionCallOutput {
                    call_id: "call_a".to_string(),
                    output: FunctionCallOutputPayload::from_text("ok".to_string()),
                },
                ResponseItem::Message {
                    id: None,
                    role: "user".to_string(),
                    content: vec![ContentItem::InputText {
                        text: "thanks, now another".to_string(),
                    }],
                    phase: None,
                },
            ],
            tools: Vec::new(),
            tool_choice: "none".to_string(),
            parallel_tool_calls: false,
            reasoning: None,
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: None,
            client_metadata: None,
        };

        let converted = convert_request(WireApi::AnthropicMessages, &request)
            .expect("anthropic conversion should succeed");

        assert_eq!(
            converted.body,
            json!({
                "model": "claude",
                "max_tokens": 8192,
                "messages": [
                    {
                        "role": "user",
                        "content": [{"type": "text", "text": "do work"}]
                    },
                    {
                        "role": "assistant",
                        "content": [
                            {
                                "type": "thinking",
                                "thinking": "planning",
                                "signature": "sig-merge"
                            },
                            {"type": "text", "text": "let me look it up"},
                            {
                                "type": "tool_use",
                                "id": "call_a",
                                "name": "lookup",
                                "input": {}
                            }
                        ]
                    },
                    {
                        "role": "user",
                        "content": [
                            {
                                "type": "tool_result",
                                "tool_use_id": "call_a",
                                "content": "ok"
                            },
                            {"type": "text", "text": "thanks, now another"}
                        ]
                    }
                ],
                "stream": true
            })
        );
    }

    #[test]
    fn anthropic_omits_thinking_block_without_signature() {
        let request = ResponsesApiRequest {
            model: "claude".to_string(),
            instructions: String::new(),
            input: vec![
                ResponseItem::Reasoning {
                    id: String::new(),
                    summary: Vec::new(),
                    content: Some(vec![ReasoningItemContent::Text {
                        text: "deliberating without signature".to_string(),
                    }]),
                    encrypted_content: None,
                },
                ResponseItem::FunctionCall {
                    id: None,
                    name: "lookup".to_string(),
                    namespace: None,
                    arguments: "{}".to_string(),
                    call_id: "call_a".to_string(),
                },
            ],
            tools: Vec::new(),
            tool_choice: "none".to_string(),
            parallel_tool_calls: false,
            reasoning: None,
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: None,
            client_metadata: None,
        };

        let converted = convert_request(WireApi::AnthropicMessages, &request)
            .expect("anthropic conversion should succeed");

        assert_eq!(
            converted.body,
            json!({
                "model": "claude",
                "max_tokens": 8192,
                "messages": [{
                    "role": "assistant",
                    "content": [{
                        "type": "tool_use",
                        "id": "call_a",
                        "name": "lookup",
                        "input": {}
                    }]
                }],
                "stream": true
            })
        );
    }

    #[test]
    fn anthropic_image_conversion_uses_base64_source() {
        let request = ResponsesApiRequest {
            model: "claude".to_string(),
            instructions: String::new(),
            input: vec![ResponseItem::Message {
                id: None,
                role: "user".to_string(),
                content: vec![
                    ContentItem::InputText {
                        text: "describe".to_string(),
                    },
                    ContentItem::InputImage {
                        image_url: "data:image/png;base64,Zm9v".to_string(),
                        detail: None,
                    },
                ],
                phase: None,
            }],
            tools: Vec::new(),
            tool_choice: "none".to_string(),
            parallel_tool_calls: false,
            reasoning: None,
            store: false,
            stream: true,
            include: Vec::new(),
            service_tier: None,
            prompt_cache_key: None,
            text: None,
            client_metadata: None,
        };

        let converted = convert_request(WireApi::AnthropicMessages, &request)
            .expect("anthropic conversion should succeed");

        assert_eq!(
            converted.body,
            json!({
                "model": "claude",
                "max_tokens": 8192,
                "messages": [{
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "describe"},
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": "image/png",
                                "data": "Zm9v"
                            }
                        }
                    ]
                }],
                "stream": true
            })
        );
    }
}
