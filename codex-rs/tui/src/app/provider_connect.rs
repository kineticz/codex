use super::*;
use crate::app_server_session::AppServerBootstrap;
use crate::render::renderable::ColumnRenderable;
use codex_app_server_protocol::ProviderAuthKind;
use codex_app_server_protocol::ProviderConnectParams;
use codex_app_server_protocol::ProviderConnectTarget;
use codex_app_server_protocol::ProviderDetails;
use codex_app_server_protocol::ProviderSummary;
use codex_app_server_protocol::ProviderWireApi;

fn provider_picker_params(providers: &[ProviderSummary]) -> SelectionViewParams {
    let mut header = ColumnRenderable::new();
    header.push(Line::from("Connect Provider".bold()));
    header.push(Line::from(
        "Select a provider to connect or make active for the current Codex config.".dim(),
    ));

    let initial_selected_idx = providers.iter().position(|provider| provider.is_default);
    let items = providers
        .iter()
        .map(|provider| {
            let provider_id = provider.id.clone();
            let mut status = if provider.is_default {
                "Active".to_string()
            } else if provider.is_configured {
                "Configured".to_string()
            } else {
                "Available".to_string()
            };
            if provider.has_stored_secret {
                status.push_str(" · stored secret");
            }

            let description = format!(
                "{} · {} · {}",
                provider.id,
                provider_auth_label(provider.auth_kind),
                provider_wire_api_list(&provider.supported_wire_apis),
            );
            let selected_description = if provider.is_default {
                Some("Current default provider.".to_string())
            } else if provider.is_configured {
                Some("Press Enter to make this provider active.".to_string())
            } else {
                Some("Press Enter to connect and make this provider active.".to_string())
            };

            SelectionItem {
                name: provider.display_name.clone(),
                description: Some(format!("{status} · {description}")),
                is_current: provider.is_default,
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::ConnectProvider {
                        provider_id: provider_id.clone(),
                        model: None,
                    });
                })],
                dismiss_on_select: true,
                search_value: Some(format!("{} {}", provider.display_name, provider.id)),
                selected_description,
                ..Default::default()
            }
        })
        .collect();

    SelectionViewParams {
        header: Box::new(header),
        footer_hint: Some(standard_popup_hint_line()),
        items,
        is_searchable: true,
        search_placeholder: Some("Type to search providers".to_string()),
        initial_selected_idx,
        ..Default::default()
    }
}

fn provider_auth_label(auth_kind: ProviderAuthKind) -> &'static str {
    match auth_kind {
        ProviderAuthKind::ManagedOpenAi => "ChatGPT auth",
        ProviderAuthKind::ApiKey => "API key",
        ProviderAuthKind::Aws => "AWS auth",
        ProviderAuthKind::None => "No auth",
    }
}

fn provider_wire_api_list(wire_apis: &[ProviderWireApi]) -> String {
    wire_apis
        .iter()
        .map(|wire_api| match wire_api {
            ProviderWireApi::Responses => "responses",
            ProviderWireApi::AnthropicMessages => "anthropic-messages",
            ProviderWireApi::OpenAiChatCompletions => "openai-chat-completions",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn can_connect_without_prompt(provider: &ProviderDetails, remote_session: bool) -> bool {
    match provider.auth_kind {
        ProviderAuthKind::ApiKey => {
            provider.has_stored_secret
                || remote_session
                || provider
                    .env_key
                    .as_deref()
                    .is_some_and(|env_key| std::env::var_os(env_key).is_some())
        }
        ProviderAuthKind::ManagedOpenAi | ProviderAuthKind::Aws | ProviderAuthKind::None => true,
    }
}

fn missing_provider_auth_hint(provider: &ProviderDetails) -> Option<String> {
    provider
        .env_key
        .as_ref()
        .map(|env_key| format!("Set {env_key} and restart Codex, then run /connect again."))
        .or_else(|| {
            provider
                .env_key_instructions
                .clone()
                .filter(|instructions| !instructions.is_empty())
        })
}

fn select_connected_provider_model(
    requested_model: Option<&str>,
    current_model: Option<&str>,
    available_models: &[ModelPreset],
) -> Option<String> {
    let contains = |candidate: &str| {
        available_models
            .iter()
            .any(|model| model.model == candidate)
    };

    requested_model
        .filter(|candidate| contains(candidate))
        .map(str::to_string)
        .or_else(|| {
            current_model
                .filter(|candidate| contains(candidate))
                .map(str::to_string)
        })
        .or_else(|| {
            available_models
                .iter()
                .find(|model| model.is_default)
                .map(|model| model.model.clone())
        })
        .or_else(|| available_models.first().map(|model| model.model.clone()))
}

fn requested_model_fallback_hint(
    requested_model: Option<&str>,
    chosen_model: Option<&str>,
    provider_name: &str,
    available_models: &[ModelPreset],
) -> Option<String> {
    let requested_model = requested_model?;
    if available_models
        .iter()
        .any(|model| model.model == requested_model)
    {
        return None;
    }

    chosen_model.map(|chosen_model| {
        format!(
            "Requested model {requested_model} is unavailable on {provider_name}; using {chosen_model}."
        )
    })
}

impl App {
    pub(super) async fn open_provider_picker(&mut self, app_server: &mut AppServerSession) {
        match app_server.provider_list_all().await {
            Ok(providers) if providers.is_empty() => {
                self.chat_widget
                    .add_info_message("No providers are available right now.".to_string(), None);
            }
            Ok(providers) => {
                self.chat_widget
                    .show_selection_view(provider_picker_params(&providers));
            }
            Err(err) => {
                self.chat_widget
                    .add_error_message(format!("Failed to load providers: {err}"));
            }
        }
    }

    pub(super) async fn connect_provider(
        &mut self,
        app_server: &mut AppServerSession,
        provider_id: String,
        requested_model: Option<String>,
    ) {
        let provider = match app_server.provider_read(provider_id.clone()).await {
            Ok(response) => response.provider,
            Err(err) => {
                self.chat_widget
                    .add_error_message(format!("Failed to read provider {provider_id}: {err}"));
                return;
            }
        };

        if !can_connect_without_prompt(&provider, app_server.is_remote()) {
            self.chat_widget.add_info_message(
                format!(
                    "{} needs an API key before it can be activated from the TUI.",
                    provider.display_name
                ),
                missing_provider_auth_hint(&provider),
            );
            return;
        }

        if provider.is_default && requested_model.is_none() {
            self.chat_widget.add_info_message(
                format!("{} is already the active provider.", provider.display_name),
                None,
            );
            return;
        }

        if provider.is_configured {
            if let Err(err) = app_server
                .provider_default_set(provider.id.clone(), requested_model.clone())
                .await
            {
                self.chat_widget.add_error_message(format!(
                    "Failed to activate {}: {err}",
                    provider.display_name
                ));
                return;
            }
        } else if let Err(err) = app_server
            .provider_connect(ProviderConnectParams {
                target: ProviderConnectTarget::Curated {
                    lookup: provider_id.clone(),
                },
                wire_api: None,
                base_url: None,
                default_model: requested_model.clone(),
                set_as_default: true,
                secret: None,
            })
            .await
        {
            self.chat_widget.add_error_message(format!(
                "Failed to connect {}: {err}",
                provider.display_name
            ));
            return;
        }

        self.refresh_in_memory_config_from_disk_best_effort("connecting a provider")
            .await;

        let bootstrap = match app_server.bootstrap(&self.config).await {
            Ok(bootstrap) => bootstrap,
            Err(err) => {
                self.chat_widget.add_info_message(
                    format!("Connected {}.", provider.display_name),
                    Some(format!("Failed to refresh provider models yet: {err}")),
                );
                if self.active_thread_id.is_some() {
                    self.chat_widget.submit_op(AppCommand::reload_user_config());
                }
                return;
            }
        };

        let chosen_model = self
            .finalize_provider_selection(
                app_server,
                &provider,
                requested_model.as_deref(),
                &bootstrap,
            )
            .await;

        let mut hint_parts = Vec::new();
        if let Some(model) = chosen_model.as_deref() {
            hint_parts.push(format!("Active model: {model}."));
        }
        if let Some(fallback_hint) = requested_model_fallback_hint(
            requested_model.as_deref(),
            chosen_model.as_deref(),
            &provider.display_name,
            &bootstrap.available_models,
        ) {
            hint_parts.push(fallback_hint);
        }
        if app_server.is_remote()
            && provider.auth_kind == ProviderAuthKind::ApiKey
            && !provider.has_stored_secret
            && let Some(env_key) = provider.env_key.as_deref()
        {
            hint_parts.push(format!(
                "Requests will use {env_key} from the remote app-server environment."
            ));
        }

        self.chat_widget.add_info_message(
            format!("Connected {}.", provider.display_name),
            (!hint_parts.is_empty()).then_some(hint_parts.join(" ")),
        );
    }

    async fn finalize_provider_selection(
        &mut self,
        app_server: &mut AppServerSession,
        provider: &ProviderDetails,
        requested_model: Option<&str>,
        bootstrap: &AppServerBootstrap,
    ) -> Option<String> {
        let chosen_model = select_connected_provider_model(
            requested_model,
            self.config.model.as_deref(),
            &bootstrap.available_models,
        );

        if let Some(model) = chosen_model.as_deref()
            && self.config.model.as_deref() != Some(model)
        {
            if let Err(err) = app_server
                .provider_default_set(provider.id.clone(), Some(model.to_string()))
                .await
            {
                self.chat_widget.add_error_message(format!(
                    "Connected {}, but failed to persist model {model}: {err}",
                    provider.display_name
                ));
            } else {
                self.refresh_in_memory_config_from_disk_best_effort(
                    "setting the connected provider model",
                )
                .await;
            }
        }

        self.feedback_audience = bootstrap.feedback_audience;
        self.chat_widget.update_account_state(
            bootstrap.status_account_display.clone(),
            bootstrap.plan_type,
            bootstrap.has_chatgpt_account,
        );
        self.model_catalog = Arc::new(ModelCatalog::new(bootstrap.available_models.clone()));
        self.chat_widget
            .set_model_catalog(self.model_catalog.clone());
        if let Some(model) = chosen_model.as_deref() {
            self.chat_widget.set_model(model);
        }
        if self.active_thread_id.is_some() {
            self.chat_widget.submit_op(AppCommand::reload_user_config());
        }

        chosen_model
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_event_sender::AppEventSender;
    use crate::bottom_pane::ListSelectionView;
    use crate::keymap::RuntimeKeymap;
    use codex_protocol::openai_models::InputModality;
    use insta::assert_snapshot;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use tokio::sync::mpsc::unbounded_channel;

    fn test_model_preset(model: &str, is_default: bool) -> ModelPreset {
        ModelPreset {
            id: model.to_string(),
            model: model.to_string(),
            display_name: model.to_string(),
            description: String::new(),
            default_reasoning_effort: ReasoningEffortConfig::Medium,
            supported_reasoning_efforts: vec![],
            supports_personality: false,
            additional_speed_tiers: vec![],
            service_tiers: vec![],
            is_default,
            upgrade: None,
            show_in_picker: true,
            availability_nux: None,
            supported_in_api: true,
            input_modalities: vec![InputModality::Text, InputModality::Image],
        }
    }

    fn app_event_sender() -> AppEventSender {
        let (tx, _rx) = unbounded_channel();
        AppEventSender::new(tx)
    }

    fn render_picker(params: SelectionViewParams, width: u16) -> String {
        let view =
            ListSelectionView::new(params, app_event_sender(), RuntimeKeymap::defaults().list);
        let height = view.desired_height(width);
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        view.render(area, &mut buf);
        render_buffer(&buf)
    }

    fn render_buffer(buf: &Buffer) -> String {
        let area = buf.area();
        (0..area.height)
            .map(|row| {
                let mut line = String::new();
                for col in 0..area.width {
                    let symbol = buf[(col, row)].symbol();
                    if symbol.is_empty() {
                        line.push(' ');
                    } else {
                        line.push_str(symbol);
                    }
                }
                line.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn provider_picker_snapshot() {
        let params = provider_picker_params(&[
            ProviderSummary {
                id: "openai".to_string(),
                display_name: "OpenAI".to_string(),
                auth_kind: ProviderAuthKind::ManagedOpenAi,
                supported_wire_apis: vec![ProviderWireApi::Responses],
                default_base_url: None,
                is_configured: true,
                is_default: true,
                has_stored_secret: false,
            },
            ProviderSummary {
                id: "anthropic".to_string(),
                display_name: "Anthropic".to_string(),
                auth_kind: ProviderAuthKind::ApiKey,
                supported_wire_apis: vec![ProviderWireApi::AnthropicMessages],
                default_base_url: Some("https://api.anthropic.com/v1".to_string()),
                is_configured: false,
                is_default: false,
                has_stored_secret: false,
            },
            ProviderSummary {
                id: "deepseek".to_string(),
                display_name: "DeepSeek".to_string(),
                auth_kind: ProviderAuthKind::ApiKey,
                supported_wire_apis: vec![ProviderWireApi::OpenAiChatCompletions],
                default_base_url: Some("https://api.deepseek.com/v1".to_string()),
                is_configured: true,
                is_default: false,
                has_stored_secret: true,
            },
        ]);

        assert_snapshot!(
            "provider_connect_picker",
            render_picker(params, /*width*/ 96)
        );
    }

    #[test]
    fn requested_model_falls_back_to_provider_default() {
        let models = vec![
            test_model_preset("claude-sonnet-4-5", true),
            test_model_preset("claude-opus-4-1", false),
        ];

        let chosen =
            select_connected_provider_model(Some("missing-model"), Some("also-missing"), &models);

        assert_eq!(chosen.as_deref(), Some("claude-sonnet-4-5"));
    }
}
