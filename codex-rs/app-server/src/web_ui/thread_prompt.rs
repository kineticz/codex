use anyhow::Context;
use anyhow::Result;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::UserInput;
use codex_arg0::Arg0DispatchPaths;
use codex_core::config::Config;
use codex_utils_absolute_path::AbsolutePathBuf;
use serde::Deserialize;

use super::thread_browser::request_typed;
use super::thread_browser::start_web_ui_client;
use crate::in_process::InProcessClientHandle;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ThreadPromptForm {
    pub(crate) thread_id: Option<String>,
    pub(crate) prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThreadPromptOutcome {
    pub(crate) thread_id: String,
    pub(crate) turn_id: String,
    pub(crate) created_thread: bool,
}

pub(crate) struct PendingThreadPrompt {
    outcome: ThreadPromptOutcome,
    client: InProcessClientHandle,
}

impl PendingThreadPrompt {
    pub(crate) fn outcome(&self) -> &ThreadPromptOutcome {
        &self.outcome
    }

    pub(crate) fn into_parts(self) -> (ThreadPromptOutcome, InProcessClientHandle) {
        (self.outcome, self.client)
    }
}

pub(crate) async fn start_thread_prompt(
    codex_home: &AbsolutePathBuf,
    arg0_paths: &Arg0DispatchPaths,
    config: &Config,
    form: ThreadPromptForm,
) -> Result<PendingThreadPrompt> {
    let prompt = normalized_required(form.prompt, "prompt")?;
    let existing_thread_id = normalized_optional(form.thread_id);
    let client = start_web_ui_client(codex_home, arg0_paths, config).await?;
    let result = async {
        let (thread_id, created_thread) = if let Some(thread_id) = existing_thread_id {
            let response: ThreadResumeResponse = request_typed(
                &client,
                ClientRequest::ThreadResume {
                    request_id: RequestId::Integer(21),
                    params: ThreadResumeParams {
                        thread_id,
                        ..ThreadResumeParams::default()
                    },
                },
                "thread/resume",
            )
            .await?;
            (response.thread.id, false)
        } else {
            let response: ThreadStartResponse = request_typed(
                &client,
                ClientRequest::ThreadStart {
                    request_id: RequestId::Integer(20),
                    params: ThreadStartParams::default(),
                },
                "thread/start",
            )
            .await?;
            (response.thread.id, true)
        };

        let response: TurnStartResponse = request_typed(
            &client,
            ClientRequest::TurnStart {
                request_id: RequestId::Integer(22),
                params: TurnStartParams {
                    thread_id: thread_id.clone(),
                    input: vec![UserInput::Text {
                        text: prompt,
                        text_elements: Vec::new(),
                    }],
                    ..TurnStartParams::default()
                },
            },
            "turn/start",
        )
        .await?;

        Ok(ThreadPromptOutcome {
            thread_id,
            turn_id: response.turn.id,
            created_thread,
        })
    }
    .await;

    match result {
        Ok(outcome) => Ok(PendingThreadPrompt { outcome, client }),
        Err(err) => {
            client
                .shutdown()
                .await
                .context("failed to shut down prompt submission app-server client")?;
            Err(err)
        }
    }
}

#[cfg(test)]
pub(crate) async fn submit_thread_prompt(
    codex_home: &AbsolutePathBuf,
    arg0_paths: &Arg0DispatchPaths,
    config: &Config,
    form: ThreadPromptForm,
) -> Result<ThreadPromptOutcome> {
    let pending = start_thread_prompt(codex_home, arg0_paths, config, form).await?;
    let (outcome, client) = pending.into_parts();
    client
        .shutdown()
        .await
        .context("failed to shut down prompt submission app-server client")?;

    Ok(outcome)
}

fn normalized_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let value = value.trim().to_string();
        (!value.is_empty()).then_some(value)
    })
}

fn normalized_required(value: String, field_name: &str) -> Result<String> {
    normalized_optional(Some(value)).with_context(|| format!("{field_name} must not be empty"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_test_support::create_mock_responses_server_repeating_assistant;
    use pretty_assertions::assert_eq;
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;
    use tokio::runtime::Builder;

    use crate::web_ui::thread_browser::load_thread_browser_state;

    fn create_runtime_config(codex_home: &Path, server_uri: &str) -> std::io::Result<()> {
        fs::write(
            codex_home.join("config.toml"),
            format!(
                r#"
model = "mock-model"
approval_policy = "never"
sandbox_mode = "read-only"

model_provider = "mock_provider"

[model_providers.mock_provider]
name = "Mock provider for test"
base_url = "{server_uri}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
"#
            ),
        )
    }

    async fn build_test_config(codex_home: &Path) -> Config {
        Config::load_default_with_cli_overrides_for_codex_home(codex_home.to_path_buf(), Vec::new())
            .await
            .expect("default config should load")
    }

    #[test]
    fn submit_thread_prompt_starts_new_thread() {
        Builder::new_multi_thread()
            .worker_threads(1)
            .thread_stack_size(16 * 1024 * 1024)
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async {
                let server = create_mock_responses_server_repeating_assistant("Done").await;
                let codex_home_dir = TempDir::new().expect("temp dir");
                create_runtime_config(codex_home_dir.path(), &server.uri()).expect("config");
                let codex_home = AbsolutePathBuf::from_absolute_path(codex_home_dir.path())
                    .expect("absolute codex home");
                let config = build_test_config(codex_home.as_path()).await;
                let arg0_paths = Arg0DispatchPaths {
                    codex_self_exe: Some(codex_home.as_path().join("stub-codex-web")),
                    ..Arg0DispatchPaths::default()
                };

                let outcome = submit_thread_prompt(
                    &codex_home,
                    &arg0_paths,
                    &config,
                    ThreadPromptForm {
                        thread_id: None,
                        prompt: "Hello from web prompt".to_string(),
                    },
                )
                .await
                .expect("prompt submit should succeed");

                assert!(outcome.created_thread);
                assert!(!outcome.turn_id.is_empty());

                let browser = load_thread_browser_state(
                    &codex_home,
                    &arg0_paths,
                    &config,
                    Some(outcome.thread_id.as_str()),
                )
                .await
                .expect("thread browser state");

                assert_eq!(browser.selected_thread_id, Some(outcome.thread_id.clone()));
                assert_eq!(browser.threads.len(), 1);
                let selected_thread = browser.selected_thread.expect("selected thread");
                assert_eq!(selected_thread.id, outcome.thread_id);
                assert_eq!(selected_thread.turns.len(), 1);
                assert!(
                    selected_thread.turns[0]
                        .items
                        .iter()
                        .any(|item| item.kind == "User"
                            && item.body.contains("Hello from web prompt"))
                );
            });
    }

    #[test]
    fn submit_thread_prompt_rejects_empty_prompt() {
        let err =
            normalized_required("   ".to_string(), "prompt").expect_err("empty prompt should fail");

        assert_eq!(err.to_string(), "prompt must not be empty");
    }
}
