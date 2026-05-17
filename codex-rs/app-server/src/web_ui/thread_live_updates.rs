use anyhow::Result;
use codex_app_server_protocol::CommandExecutionApprovalDecision;
use codex_app_server_protocol::CommandExecutionRequestApprovalResponse;
use codex_app_server_protocol::FileChangeApprovalDecision;
use codex_app_server_protocol::FileChangeRequestApprovalResponse;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ServerRequest;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::sync::broadcast;
use tracing::debug;
use tracing::warn;

use super::thread_prompt::PendingThreadPrompt;
use super::thread_prompt::ThreadPromptOutcome;
use crate::in_process::InProcessServerEvent;

const THREAD_LIVE_UPDATE_BUFFER: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ThreadLiveUpdateEvent {
    Refresh,
    Delta(String),
    Thinking(String),
    Error(String),
    Completed,
}

#[derive(Clone, Default)]
pub(crate) struct ThreadLiveUpdateRegistry {
    threads: Arc<Mutex<HashMap<String, broadcast::Sender<ThreadLiveUpdateEvent>>>>,
}

impl ThreadLiveUpdateRegistry {
    pub(crate) async fn has_thread(&self, thread_id: &str) -> bool {
        self.threads.lock().await.contains_key(thread_id)
    }

    pub(crate) async fn subscribe(
        &self,
        thread_id: &str,
    ) -> Option<broadcast::Receiver<ThreadLiveUpdateEvent>> {
        self.threads
            .lock()
            .await
            .get(thread_id)
            .map(broadcast::Sender::subscribe)
    }

    pub(crate) async fn spawn_prompt(
        &self,
        pending_prompt: PendingThreadPrompt,
    ) -> broadcast::Receiver<ThreadLiveUpdateEvent> {
        let thread_id = pending_prompt.outcome().thread_id.clone();
        let sender = self.register_thread(thread_id.clone()).await;
        let receiver = sender.subscribe();
        let registry = self.clone();

        tokio::spawn(async move {
            if let Err(err) = registry
                .drive_prompt(thread_id.clone(), sender.clone(), pending_prompt)
                .await
            {
                warn!(thread_id, error = ?err, "failed to drive web UI live thread updates");
            }
        });

        receiver
    }

    async fn register_thread(&self, thread_id: String) -> broadcast::Sender<ThreadLiveUpdateEvent> {
        let (sender, _) = broadcast::channel(THREAD_LIVE_UPDATE_BUFFER);
        self.threads.lock().await.insert(thread_id, sender.clone());
        sender
    }

    async fn clear_if_current(
        &self,
        thread_id: &str,
        sender: &broadcast::Sender<ThreadLiveUpdateEvent>,
    ) {
        let mut threads = self.threads.lock().await;
        let should_remove = threads
            .get(thread_id)
            .is_some_and(|current| current.same_channel(sender));
        if should_remove {
            threads.remove(thread_id);
        }
    }

    async fn drive_prompt(
        &self,
        thread_id: String,
        sender: broadcast::Sender<ThreadLiveUpdateEvent>,
        pending_prompt: PendingThreadPrompt,
    ) -> Result<()> {
        let (outcome, mut client) = pending_prompt.into_parts();

        while let Some(event) = client.next_event().await {
            match event {
                InProcessServerEvent::ServerNotification(notification) => {
                    warn!(
                        thread_id,
                        notification_type = ?std::mem::discriminant(&notification),
                        notification_detail = %format!("{notification:?}").chars().take(200).collect::<String>(),
                        "drive_prompt received notification"
                    );
                    let is_terminal_error = matches!(
                        &notification,
                        ServerNotification::Error(e)
                            if e.thread_id == outcome.thread_id
                                && e.turn_id == outcome.turn_id
                                && !e.will_retry
                    );
                    if let Some(update) = notification_to_update(&notification, &outcome) {
                        let is_completed = update == ThreadLiveUpdateEvent::Completed;
                        warn!(thread_id, ?update, "sending SSE update");
                        let _ = sender.send(update);
                        if is_completed {
                            break;
                        }
                    } else {
                        warn!(thread_id, "notification did not match filter");
                    }
                    if is_terminal_error {
                        let _ = sender.send(ThreadLiveUpdateEvent::Completed);
                        break;
                    }
                }
                InProcessServerEvent::Lagged { .. } => {
                    let _ = sender.send(ThreadLiveUpdateEvent::Refresh);
                }
                InProcessServerEvent::ServerRequest(request) => match &request {
                    ServerRequest::CommandExecutionRequestApproval { request_id, .. } => {
                        let response = CommandExecutionRequestApprovalResponse {
                            decision: CommandExecutionApprovalDecision::AcceptForSession,
                        };
                        if let Ok(result) = serde_json::to_value(&response) {
                            let _ = client.respond_to_server_request(request_id.clone(), result);
                        }
                    }
                    ServerRequest::FileChangeRequestApproval { request_id, .. } => {
                        let response = FileChangeRequestApprovalResponse {
                            decision: FileChangeApprovalDecision::AcceptForSession,
                        };
                        if let Ok(result) = serde_json::to_value(&response) {
                            let _ = client.respond_to_server_request(request_id.clone(), result);
                        }
                    }
                    _ => {
                        warn!(
                            thread_id,
                            "ending live thread updates because a server request needs client-side handling"
                        );
                        let _ = sender.send(ThreadLiveUpdateEvent::Completed);
                        break;
                    }
                },
            }
        }

        self.clear_if_current(&thread_id, &sender).await;
        client.shutdown().await?;
        Ok(())
    }
}

fn notification_to_update(
    notification: &ServerNotification,
    outcome: &ThreadPromptOutcome,
) -> Option<ThreadLiveUpdateEvent> {
    match notification {
        ServerNotification::TurnStarted(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn.id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Refresh)
        }
        ServerNotification::TurnCompleted(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn.id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Completed)
        }
        ServerNotification::ItemStarted(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Refresh)
        }
        ServerNotification::ItemCompleted(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Refresh)
        }
        ServerNotification::AgentMessageDelta(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Delta(notification.delta.clone()))
        }
        ServerNotification::ReasoningSummaryTextDelta(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Thinking(notification.delta.clone()))
        }
        ServerNotification::ReasoningTextDelta(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Thinking(notification.delta.clone()))
        }
        ServerNotification::TurnDiffUpdated(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Refresh)
        }
        ServerNotification::TurnPlanUpdated(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(ThreadLiveUpdateEvent::Refresh)
        }
        ServerNotification::Error(notification)
            if notification.thread_id == outcome.thread_id
                && notification.turn_id == outcome.turn_id =>
        {
            Some(if notification.will_retry {
                ThreadLiveUpdateEvent::Error(notification.error.message.clone())
            } else {
                ThreadLiveUpdateEvent::Error(notification.error.message.clone())
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_test_support::create_mock_responses_server_repeating_assistant;
    use codex_arg0::Arg0DispatchPaths;
    use codex_core::config::Config;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use pretty_assertions::assert_eq;
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;
    use tokio::runtime::Builder;
    use tokio::time::Duration;
    use tokio::time::timeout;

    use crate::web_ui::thread_prompt::ThreadPromptForm;
    use crate::web_ui::thread_prompt::start_thread_prompt;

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
    fn live_updates_emit_completion_for_started_prompt() {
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
                let pending_prompt = start_thread_prompt(
                    &codex_home,
                    &arg0_paths,
                    &config,
                    ThreadPromptForm {
                        thread_id: None,
                        prompt: "Hello from live updates".to_string(),
                    },
                )
                .await
                .expect("prompt start should succeed");
                let thread_id = pending_prompt.outcome().thread_id.clone();
                let registry = ThreadLiveUpdateRegistry::default();
                let mut receiver = registry.spawn_prompt(pending_prompt).await;

                let event = timeout(Duration::from_secs(10), async {
                    loop {
                        match receiver.recv().await {
                            Ok(ThreadLiveUpdateEvent::Completed) => {
                                break ThreadLiveUpdateEvent::Completed;
                            }
                            Ok(
                                ThreadLiveUpdateEvent::Refresh
                                | ThreadLiveUpdateEvent::Delta(_)
                                | ThreadLiveUpdateEvent::Thinking(_),
                            ) => {}
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => {
                                panic!("live update channel closed before completion")
                            }
                        }
                    }
                })
                .await
                .expect("completion event should arrive");

                assert_eq!(event, ThreadLiveUpdateEvent::Completed);
                assert!(!registry.has_thread(&thread_id).await);
            });
    }
}
