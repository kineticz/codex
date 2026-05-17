use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use codex_app_server_protocol::ClientInfo;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::InitializeParams;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::SessionSource as ApiSessionSource;
use codex_app_server_protocol::SortDirection;
use codex_app_server_protocol::Thread;
use codex_app_server_protocol::ThreadItem;
use codex_app_server_protocol::ThreadListParams;
use codex_app_server_protocol::ThreadListResponse;
use codex_app_server_protocol::ThreadReadParams;
use codex_app_server_protocol::ThreadReadResponse;
use codex_app_server_protocol::ThreadSortKey;
use codex_app_server_protocol::ThreadSourceKind;
use codex_app_server_protocol::ThreadStatus;
use codex_app_server_protocol::Turn;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use codex_arg0::Arg0DispatchPaths;
use codex_config::CloudRequirementsLoader;
use codex_config::LoaderOverrides;
use codex_config::NoopThreadConfigLoader;
use codex_core::config::Config;
use codex_exec_server::EnvironmentManager;
use codex_exec_server::ExecServerRuntimePaths;
use codex_feedback::CodexFeedback;
use codex_protocol::protocol::SessionSource;
use codex_utils_absolute_path::AbsolutePathBuf;
use serde::Deserialize;
use std::path::Path;
use std::sync::Arc;

use crate::in_process::DEFAULT_IN_PROCESS_CHANNEL_CAPACITY;
use crate::in_process::InProcessClientHandle;
use crate::in_process::InProcessStartArgs;
use crate::in_process::start;

#[derive(Debug, Clone, Default)]
pub(crate) struct ThreadBrowserState {
    pub(crate) threads: Vec<ThreadSummaryCard>,
    pub(crate) selected_thread_id: Option<String>,
    pub(crate) selected_thread: Option<ThreadDetailCard>,
    pub(crate) has_live_updates: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ThreadSummaryCard {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) preview: String,
    pub(crate) model_provider: String,
    pub(crate) source: String,
    pub(crate) status: String,
    pub(crate) updated_at: String,
    pub(crate) cwd: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ThreadDetailCard {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) preview: String,
    pub(crate) model_provider: String,
    pub(crate) source: String,
    pub(crate) status: String,
    pub(crate) is_active: bool,
    pub(crate) cwd: String,
    pub(crate) updated_at: String,
    pub(crate) turns: Vec<TurnCard>,
}

#[derive(Debug, Clone)]
pub(crate) struct TurnCard {
    pub(crate) id: String,
    pub(crate) status: String,
    pub(crate) timeline: String,
    pub(crate) items: Vec<ThreadItemCard>,
}

#[derive(Debug, Clone)]
pub(crate) struct ThreadItemCard {
    pub(crate) kind: String,
    pub(crate) body: String,
    pub(crate) tone: ThreadItemTone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThreadItemTone {
    User,
    Assistant,
    Tool,
    System,
    Thinking,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ThreadPanelQuery {
    pub(crate) selected_thread_id: Option<String>,
}

pub(crate) async fn load_thread_browser_state(
    codex_home: &AbsolutePathBuf,
    arg0_paths: &Arg0DispatchPaths,
    config: &Config,
    selected_thread_id: Option<&str>,
) -> Result<ThreadBrowserState> {
    let client = start_web_ui_client(codex_home, arg0_paths, config).await?;
    let result = async {
        let mut requested_thread_id = selected_thread_id.map(ToOwned::to_owned);
        let response: ThreadListResponse = request_typed(
            &client,
            ClientRequest::ThreadList {
                request_id: RequestId::Integer(1),
                params: ThreadListParams {
                    cursor: None,
                    limit: Some(50),
                    sort_key: Some(ThreadSortKey::UpdatedAt),
                    sort_direction: Some(SortDirection::Desc),
                    model_providers: Some(Vec::new()),
                    source_kinds: Some(vec![
                        ThreadSourceKind::Cli,
                        ThreadSourceKind::VsCode,
                        ThreadSourceKind::AppServer,
                    ]),
                    archived: Some(false),
                    cwd: None,
                    use_state_db_only: false,
                    search_term: None,
                },
            },
            "thread/list",
        )
        .await?;

        let threads = response
            .data
            .iter()
            .map(ThreadSummaryCard::from_thread)
            .collect::<Vec<_>>();
        let wants_new = requested_thread_id.as_deref() == Some("new");
        if wants_new {
            requested_thread_id = None;
        }

        let mut selected_thread = None;
        let mut selected_thread_id: Option<String> = None;
        let mut threads = threads;

        if let Some(requested_thread_id) = requested_thread_id {
            if let Ok(response) = request_typed::<ThreadReadResponse>(
                &client,
                ClientRequest::ThreadRead {
                    request_id: RequestId::Integer(2),
                    params: ThreadReadParams {
                        thread_id: requested_thread_id.clone(),
                        include_turns: true,
                    },
                },
                "thread/read",
            )
            .await
            {
                let detail = ThreadDetailCard::from_thread(response.thread);
                if !threads.iter().any(|thread| thread.id == detail.id) {
                    threads.insert(0, detail.to_summary_card());
                }
                selected_thread_id = Some(requested_thread_id);
                selected_thread = Some(detail);
            }
        }

        if selected_thread_id.is_none() && !wants_new {
            selected_thread_id = threads.first().map(|thread| thread.id.clone());
        }

        if selected_thread.is_none() {
            if let Some(thread_id) = selected_thread_id.as_deref() {
                let response: ThreadReadResponse = request_typed(
                    &client,
                    ClientRequest::ThreadRead {
                        request_id: RequestId::Integer(3),
                        params: ThreadReadParams {
                            thread_id: thread_id.to_string(),
                            include_turns: true,
                        },
                    },
                    "thread/read",
                )
                .await?;
                selected_thread = Some(ThreadDetailCard::from_thread(response.thread));
            }
        }

        Ok(ThreadBrowserState {
            threads,
            selected_thread_id,
            selected_thread,
            has_live_updates: false,
        })
    }
    .await;

    client
        .shutdown()
        .await
        .context("failed to shut down thread browser app-server client")?;

    result
}

pub(crate) async fn start_web_ui_client(
    codex_home: &AbsolutePathBuf,
    arg0_paths: &Arg0DispatchPaths,
    config: &Config,
) -> Result<InProcessClientHandle> {
    let state_db = codex_rollout::state_db::try_init(config)
        .await
        .context("failed to initialize state DB for thread browser")?;
    let environment_manager = EnvironmentManager::from_codex_home(
        codex_home.clone(),
        runtime_paths_for_web_ui(arg0_paths)
            .context("failed to resolve runtime paths for thread browser")?,
    )
    .await
    .context("failed to initialize environment manager for thread browser")?;

    // Ensure raw reasoning content is persisted so it survives thread/read
    // round-trips. Without this, thinking blocks are only visible during
    // streaming and disappear after the turn completes.
    let mut config = config.clone();
    config.show_raw_agent_reasoning = true;

    start(InProcessStartArgs {
        arg0_paths: arg0_paths.clone(),
        config: Arc::new(config),
        cli_overrides: Vec::new(),
        loader_overrides: LoaderOverrides::default(),
        strict_config: false,
        cloud_requirements: CloudRequirementsLoader::default(),
        thread_config_loader: Arc::new(NoopThreadConfigLoader),
        feedback: CodexFeedback::new(),
        log_db: None,
        state_db: Some(state_db),
        environment_manager: Arc::new(environment_manager),
        config_warnings: Vec::new(),
        session_source: SessionSource::Mcp,
        enable_codex_api_key_env: false,
        initialize: InitializeParams {
            client_info: ClientInfo {
                name: "codex-provider-web".to_string(),
                title: None,
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            capabilities: None,
        },
        channel_capacity: DEFAULT_IN_PROCESS_CHANNEL_CAPACITY,
    })
    .await
    .context("failed to start in-process app-server client for thread browser")
}

fn runtime_paths_for_web_ui(
    arg0_paths: &Arg0DispatchPaths,
) -> std::io::Result<ExecServerRuntimePaths> {
    match ExecServerRuntimePaths::from_optional_paths(
        arg0_paths.codex_self_exe.clone(),
        arg0_paths.codex_linux_sandbox_exe.clone(),
    ) {
        Ok(paths) => Ok(paths),
        Err(_) => {
            let current_exe = std::env::current_exe()?;
            ExecServerRuntimePaths::new(current_exe, None)
        }
    }
}

pub(crate) async fn request_typed<T>(
    client: &InProcessClientHandle,
    request: ClientRequest,
    method: &str,
) -> Result<T>
where
    T: serde::de::DeserializeOwned,
{
    let response = client
        .request(request)
        .await
        .with_context(|| format!("{method} transport failed in thread browser"))?;
    let response = match response {
        Ok(response) => response,
        Err(err) => {
            let details = err
                .data
                .map(|data| format!("{} (code {}, data: {data})", err.message, err.code))
                .unwrap_or_else(|| format!("{} (code {})", err.message, err.code));
            bail!("{method} failed in thread browser: {details}");
        }
    };
    serde_json::from_value(response)
        .with_context(|| format!("failed to decode {method} response in thread browser"))
}

impl ThreadSummaryCard {
    fn from_thread(thread: &Thread) -> Self {
        Self {
            id: thread.id.clone(),
            title: thread_title(thread.name.as_deref(), &thread.preview, &thread.id),
            preview: non_empty(thread.preview.as_str(), "No preview yet").to_string(),
            model_provider: thread.model_provider.clone(),
            source: session_source_label(&thread.source),
            status: thread_status_label(&thread.status),
            updated_at: format_unix_seconds(thread.updated_at),
            cwd: thread.cwd.display().to_string(),
        }
    }
}

impl ThreadDetailCard {
    fn from_thread(thread: Thread) -> Self {
        Self {
            id: thread.id.clone(),
            title: thread_title(thread.name.as_deref(), &thread.preview, &thread.id),
            preview: non_empty(thread.preview.as_str(), "No preview yet").to_string(),
            model_provider: thread.model_provider,
            source: session_source_label(&thread.source),
            is_active: matches!(thread.status, ThreadStatus::Active { .. }),
            status: thread_status_label(&thread.status),
            cwd: thread.cwd.display().to_string(),
            updated_at: format_unix_seconds(thread.updated_at),
            turns: thread.turns.into_iter().map(TurnCard::from_turn).collect(),
        }
    }

    fn to_summary_card(&self) -> ThreadSummaryCard {
        ThreadSummaryCard {
            id: self.id.clone(),
            title: self.title.clone(),
            preview: self.preview.clone(),
            model_provider: self.model_provider.clone(),
            source: self.source.clone(),
            status: self.status.clone(),
            updated_at: self.updated_at.clone(),
            cwd: self.cwd.clone(),
        }
    }
}

impl TurnCard {
    fn from_turn(turn: Turn) -> Self {
        let timeline = match (turn.started_at, turn.completed_at) {
            (Some(started_at), Some(completed_at)) => {
                format!(
                    "{} -> {}",
                    format_unix_seconds(started_at),
                    format_unix_seconds(completed_at)
                )
            }
            (Some(started_at), None) => format!("started {}", format_unix_seconds(started_at)),
            (None, Some(completed_at)) => {
                format!("completed {}", format_unix_seconds(completed_at))
            }
            (None, None) => "no timing metadata".to_string(),
        };

        Self {
            id: turn.id,
            status: turn_status_label(turn.status),
            timeline,
            items: turn
                .items
                .into_iter()
                .map(ThreadItemCard::from_item)
                .collect(),
        }
    }
}

impl ThreadItemCard {
    fn from_item(item: ThreadItem) -> Self {
        match item {
            ThreadItem::UserMessage { content, .. } => Self {
                kind: "User".to_string(),
                body: summarize_user_inputs(&content),
                tone: ThreadItemTone::User,
            },
            ThreadItem::HookPrompt { fragments, .. } => Self {
                kind: "Hook prompt".to_string(),
                body: truncate_body(
                    &fragments
                        .into_iter()
                        .map(|fragment| fragment.text)
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                ),
                tone: ThreadItemTone::System,
            },
            ThreadItem::AgentMessage { text, .. } => Self {
                kind: "Assistant".to_string(),
                body: truncate_body(&text),
                tone: ThreadItemTone::Assistant,
            },
            ThreadItem::Plan { text, .. } => Self {
                kind: "Plan".to_string(),
                body: truncate_body(&text),
                tone: ThreadItemTone::System,
            },
            ThreadItem::Reasoning {
                summary, content, ..
            } => Self {
                kind: "Reasoning".to_string(),
                body: join_sections(&summary, &content),
                tone: ThreadItemTone::Thinking,
            },
            ThreadItem::CommandExecution {
                command,
                aggregated_output,
                exit_code,
                ..
            } => Self {
                kind: "Command".to_string(),
                body: truncate_body(&command_execution_body(
                    &command,
                    aggregated_output.as_deref(),
                    exit_code,
                )),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::FileChange { changes, .. } => Self {
                kind: "File change".to_string(),
                body: format!("{} file change(s) proposed or applied.", changes.len()),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::McpToolCall {
                server,
                tool,
                status,
                ..
            } => Self {
                kind: "MCP tool".to_string(),
                body: format!("{server} / {tool} | {status:?}"),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::DynamicToolCall {
                namespace,
                tool,
                status,
                ..
            } => Self {
                kind: "Dynamic tool".to_string(),
                body: namespace
                    .map(|namespace| format!("{namespace} / {tool} | {status:?}"))
                    .unwrap_or_else(|| format!("{tool} | {status:?}")),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::CollabAgentToolCall {
                tool,
                status,
                prompt,
                ..
            } => Self {
                kind: "Collab agent".to_string(),
                body: truncate_body(
                    &prompt
                        .map(|prompt| format!("{tool:?} | {status:?}\n\n{prompt}"))
                        .unwrap_or_else(|| format!("{tool:?} | {status:?}")),
                ),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::WebSearch { query, action, .. } => Self {
                kind: "Web search".to_string(),
                body: action
                    .map(|action| format!("{query} | {action:?}"))
                    .unwrap_or(query),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::ImageView { path, .. } => Self {
                kind: "Image view".to_string(),
                body: path.display().to_string(),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::ImageGeneration {
                status,
                revised_prompt,
                result,
                saved_path,
                ..
            } => Self {
                kind: "Image generation".to_string(),
                body: truncate_body(&image_generation_body(
                    &status,
                    revised_prompt.as_deref(),
                    &result,
                    saved_path.as_ref().map(|path| path.as_path()),
                )),
                tone: ThreadItemTone::Tool,
            },
            ThreadItem::EnteredReviewMode { review, .. } => Self {
                kind: "Entered review".to_string(),
                body: review,
                tone: ThreadItemTone::System,
            },
            ThreadItem::ExitedReviewMode { review, .. } => Self {
                kind: "Exited review".to_string(),
                body: review,
                tone: ThreadItemTone::System,
            },
            ThreadItem::ContextCompaction { .. } => Self {
                kind: "Context compaction".to_string(),
                body: "Conversation history was compacted for the next turn.".to_string(),
                tone: ThreadItemTone::System,
            },
        }
    }
}

fn summarize_user_inputs(inputs: &[UserInput]) -> String {
    let summary = inputs
        .iter()
        .map(|input| match input {
            UserInput::Text { text, .. } => text.clone(),
            UserInput::Image { url, .. } => format!("[image] {url}"),
            UserInput::LocalImage { path, .. } => format!("[local image] {}", path.display()),
            UserInput::Skill { name, .. } => format!("[skill] {name}"),
            UserInput::Mention { name, path } => format!("[mention] {name} -> {path}"),
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    truncate_body(&summary)
}

fn thread_title(name: Option<&str>, preview: &str, thread_id: &str) -> String {
    name.filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            let preview = preview.trim();
            (!preview.is_empty()).then(|| preview.to_string())
        })
        .unwrap_or_else(|| thread_id.to_string())
}

fn session_source_label(source: &ApiSessionSource) -> String {
    match source {
        ApiSessionSource::Cli => "CLI".to_string(),
        ApiSessionSource::VsCode => "VS Code".to_string(),
        ApiSessionSource::Exec => "Exec".to_string(),
        ApiSessionSource::AppServer => "App server".to_string(),
        ApiSessionSource::Custom(source) => source.clone(),
        ApiSessionSource::SubAgent(_) => "Subagent".to_string(),
        ApiSessionSource::Unknown => "Unknown".to_string(),
    }
}

fn thread_status_label(status: &ThreadStatus) -> String {
    match status {
        ThreadStatus::NotLoaded => "Not loaded".to_string(),
        ThreadStatus::Idle => "Idle".to_string(),
        ThreadStatus::SystemError => "System error".to_string(),
        ThreadStatus::Active { active_flags } if active_flags.is_empty() => "Active".to_string(),
        ThreadStatus::Active { active_flags } => format!(
            "Active | {}",
            active_flags
                .iter()
                .map(|flag| format!("{flag:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn turn_status_label(status: TurnStatus) -> String {
    match status {
        TurnStatus::Completed => "Completed".to_string(),
        TurnStatus::Interrupted => "Interrupted".to_string(),
        TurnStatus::Failed => "Failed".to_string(),
        TurnStatus::InProgress => "In progress".to_string(),
    }
}

fn format_unix_seconds(seconds: i64) -> String {
    seconds.to_string()
}

fn command_execution_body(command: &str, output: Option<&str>, exit_code: Option<i32>) -> String {
    match output {
        Some(output) if !output.trim().is_empty() => {
            let exit_suffix = exit_code
                .map(|code| format!("\n\nexit={code}"))
                .unwrap_or_default();
            format!("$ {command}\n\n{output}{exit_suffix}")
        }
        _ => exit_code
            .map(|code| format!("$ {command}\n\nexit={code}"))
            .unwrap_or_else(|| format!("$ {command}")),
    }
}

fn image_generation_body(
    status: &str,
    revised_prompt: Option<&str>,
    result: &str,
    saved_path: Option<&Path>,
) -> String {
    let mut lines = vec![format!("status={status}")];
    if let Some(prompt) = revised_prompt {
        lines.push(format!("prompt={prompt}"));
    }
    lines.push(result.to_string());
    if let Some(path) = saved_path {
        lines.push(format!("saved={}", path.display()));
    }
    lines.join("\n")
}

fn truncate_body(value: &str) -> String {
    const LIMIT: usize = 900;
    let trimmed = value.trim();
    if trimmed.chars().count() <= LIMIT {
        return trimmed.to_string();
    }

    let truncated = trimmed.chars().take(LIMIT).collect::<String>();
    format!("{truncated}...")
}

fn join_sections(summary: &[String], content: &[String]) -> String {
    let mut parts = Vec::new();
    if !summary.is_empty() {
        parts.push(format!("Summary\n{}", summary.join("\n")));
    }
    if !content.is_empty() {
        parts.push(format!("Content\n{}", content.join("\n")));
    }
    parts.join("\n\n")
}

fn non_empty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_core::config::ConfigBuilder;
    use codex_protocol::ThreadId;
    use codex_protocol::protocol::SessionMeta;
    use codex_protocol::protocol::SessionMetaLine;
    use codex_protocol::protocol::SessionSource as CoreSessionSource;
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use std::fs;
    use std::fs::FileTimes;
    use std::path::PathBuf;
    use tempfile::TempDir;
    use uuid::Uuid;

    async fn build_test_config(codex_home: &Path) -> Config {
        match ConfigBuilder::default()
            .codex_home(codex_home.to_path_buf())
            .build()
            .await
        {
            Ok(config) => config,
            Err(_) => Config::load_default_with_cli_overrides_for_codex_home(
                codex_home.to_path_buf(),
                Vec::new(),
            )
            .await
            .expect("default config should load"),
        }
    }

    fn create_fake_rollout(
        codex_home: &Path,
        filename_ts: &str,
        meta_rfc3339: &str,
        preview: &str,
        model_provider: Option<&str>,
    ) -> Result<String> {
        let uuid = Uuid::now_v7().to_string();
        let thread_id = ThreadId::from_string(&uuid)?;
        let year = &filename_ts[0..4];
        let month = &filename_ts[5..7];
        let day = &filename_ts[8..10];
        let dir = codex_home.join("sessions").join(year).join(month).join(day);
        fs::create_dir_all(&dir)?;

        let file_path = dir.join(format!("rollout-{filename_ts}-{uuid}.jsonl"));
        let meta = SessionMeta {
            id: thread_id,
            forked_from_id: None,
            timestamp: meta_rfc3339.to_string(),
            cwd: PathBuf::from("/"),
            originator: "codex".to_string(),
            cli_version: "0.0.0".to_string(),
            source: CoreSessionSource::Cli,
            thread_source: None,
            agent_path: None,
            agent_nickname: None,
            agent_role: None,
            model_provider: model_provider.map(str::to_string),
            base_instructions: None,
            dynamic_tools: None,
            memory_mode: None,
        };
        let payload = serde_json::to_value(SessionMetaLine { meta, git: None })?;
        let lines = [
            json!({
                "timestamp": meta_rfc3339,
                "type": "session_meta",
                "payload": payload,
            })
            .to_string(),
            json!({
                "timestamp": meta_rfc3339,
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{"type": "input_text", "text": preview}],
                },
            })
            .to_string(),
            json!({
                "timestamp": meta_rfc3339,
                "type": "event_msg",
                "payload": {
                    "type": "user_message",
                    "message": preview,
                    "kind": "plain",
                },
            })
            .to_string(),
        ];
        fs::write(&file_path, lines.join("\n") + "\n")?;
        let parsed = chrono::DateTime::parse_from_rfc3339(meta_rfc3339)
            .expect("timestamp should parse")
            .with_timezone(&chrono::Utc);
        let times = FileTimes::new().set_modified(parsed.into());
        fs::OpenOptions::new()
            .append(true)
            .open(&file_path)?
            .set_times(times)?;

        Ok(uuid)
    }

    fn create_minimal_config(codex_home: &Path) -> std::io::Result<()> {
        fs::write(
            codex_home.join("config.toml"),
            r#"
model = "mock-model"
approval_policy = "never"
"#,
        )
    }

    #[test]
    fn thread_browser_lists_recent_threads() {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_stack_size(16 * 1024 * 1024)
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async {
                let codex_home_dir = TempDir::new().expect("temp dir");
                let codex_home = AbsolutePathBuf::from_absolute_path(codex_home_dir.path())
                    .expect("absolute codex home");
                create_minimal_config(codex_home.as_path()).expect("minimal config");
                let config = build_test_config(codex_home.as_path()).await;
                let thread_id = create_fake_rollout(
                    codex_home.as_path(),
                    "2026-02-01T10-00-00",
                    "2026-02-01T10:00:00Z",
                    "Thread browser fixture",
                    Some("mock-provider"),
                )
                .expect("fake rollout");

                let arg0_paths = Arg0DispatchPaths {
                    codex_self_exe: Some(codex_home.as_path().join("stub-codex-web")),
                    ..Arg0DispatchPaths::default()
                };
                let browser = load_thread_browser_state(&codex_home, &arg0_paths, &config, None)
                    .await
                    .expect("thread browser state");

                assert_eq!(browser.threads.len(), 1);
                assert_eq!(browser.selected_thread_id, Some(thread_id.clone()));
                assert_eq!(
                    browser
                        .selected_thread
                        .as_ref()
                        .map(|thread| thread.id.clone()),
                    Some(thread_id),
                );
            });
    }
}
