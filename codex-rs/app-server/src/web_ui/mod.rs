mod render;
mod thread_browser;
mod thread_live_updates;
mod thread_prompt;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use axum::Form;
use axum::Json;
use axum::Router;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::Html;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::response::sse::Event;
use axum::response::sse::KeepAlive;
use axum::response::sse::Sse;
use axum::routing::get;
use axum::routing::post;
use codex_arg0::Arg0DispatchPaths;
use codex_core::config::Config;
use codex_core::config::find_codex_home;
use codex_model_provider_info::ModelProviderInfo;
use codex_model_provider_info::WireApi;
use codex_provider_connect::ConnectProviderRequest;
use codex_provider_connect::CustomProviderAuth;
use codex_provider_connect::CustomProviderDefinition;
use codex_provider_connect::ProviderAuthKind;
use codex_provider_connect::ProviderConnectTarget;
use codex_provider_connect::ProviderConnectionManager;
use codex_provider_connect::ProviderEndpoint;
use codex_provider_connect::ProviderSecret;
use codex_provider_connect::curated_provider_catalog;
use codex_provider_connect::resolve_preferred_wire_api;
use codex_utils_absolute_path::AbsolutePathBuf;
use serde::Deserialize;
use std::collections::HashMap;
use std::collections::HashSet;
use std::convert::Infallible;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio::task;
use toml::Value as TomlValue;
use tracing::info;

use self::thread_browser::ThreadBrowserState;
use self::thread_browser::ThreadPanelQuery;
use self::thread_browser::load_thread_browser_state;
use self::thread_live_updates::ThreadLiveUpdateEvent;
use self::thread_live_updates::ThreadLiveUpdateRegistry;
use self::thread_prompt::ThreadPromptForm;
use self::thread_prompt::start_thread_prompt;

/// Start a local provider-management web interface backed by the existing
/// provider-connect configuration layer.
pub async fn run_provider_web_ui(
    arg0_paths: Arg0DispatchPaths,
    bind_address: SocketAddr,
    codex_home: Option<PathBuf>,
) -> Result<()> {
    let codex_home = resolve_codex_home(codex_home)?;
    let listener = TcpListener::bind(bind_address)
        .await
        .with_context(|| format!("failed to bind provider web UI to {bind_address}"))?;
    let local_addr = listener
        .local_addr()
        .context("failed to resolve provider web UI listener address")?;
    info!("provider web UI listening on http://{local_addr}");

    axum::serve(
        listener,
        provider_web_router(WebUiState {
            codex_home,
            arg0_paths,
            live_updates: ThreadLiveUpdateRegistry::default(),
        }),
    )
    .await
    .context("provider web UI server failed")
}

#[derive(Clone)]
struct WebUiState {
    codex_home: AbsolutePathBuf,
    arg0_paths: Arg0DispatchPaths,
    live_updates: ThreadLiveUpdateRegistry,
}

impl WebUiState {
    fn manager(&self) -> ProviderConnectionManager {
        ProviderConnectionManager::from_codex_home(self.codex_home.clone())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DashboardState {
    pub(crate) codex_home: String,
    pub(crate) config_path: String,
    pub(crate) current_provider_id: String,
    pub(crate) current_model: Option<String>,
    pub(crate) providers: Vec<ProviderCard>,
    pub(crate) thread_browser: ThreadBrowserState,
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderCard {
    pub(crate) id: String,
    pub(crate) display_name: String,
    pub(crate) aliases: Vec<String>,
    pub(crate) auth_kind: WebAuthKind,
    pub(crate) env_key: Option<String>,
    pub(crate) env_key_instructions: Option<String>,
    pub(crate) endpoints: Vec<ProviderEndpointCard>,
    pub(crate) is_curated: bool,
    pub(crate) is_configured: bool,
    pub(crate) is_current: bool,
    pub(crate) current_model: Option<String>,
    pub(crate) has_stored_secret: bool,
    pub(crate) preferred_wire_api: WireApi,
    pub(crate) known_models: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderEndpointCard {
    pub(crate) wire_api: WireApi,
    pub(crate) base_url: Option<String>,
    pub(crate) supports_websockets: bool,
}

#[derive(Debug, Default)]
struct UserProviderConfigSnapshot {
    configured_provider_ids: HashSet<String>,
    selected_provider_id: Option<String>,
    selected_model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WebAuthKind {
    ManagedOpenAi,
    ApiKey,
    Aws,
    None,
}

impl ProviderCard {
    pub(crate) fn accepts_secret_input(&self) -> bool {
        self.auth_kind == WebAuthKind::ApiKey
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlashTone {
    Success,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FlashMessage {
    pub(crate) tone: FlashTone,
    pub(crate) title: String,
    pub(crate) message: String,
}

impl FlashMessage {
    fn success(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            tone: FlashTone::Success,
            title: title.into(),
            message: message.into(),
        }
    }

    fn error(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            tone: FlashTone::Error,
            title: title.into(),
            message: message.into(),
        }
    }
}

#[derive(Deserialize)]
struct CuratedConnectForm {
    provider_id: String,
    wire_api: Option<String>,
    base_url: Option<String>,
    default_model: Option<String>,
    secret: Option<String>,
    set_as_default: Option<String>,
}

#[derive(Deserialize)]
struct CustomConnectForm {
    provider_id: String,
    display_name: String,
    base_url: String,
    wire_api: String,
    auth_kind: String,
    env_key: Option<String>,
    env_key_instructions: Option<String>,
    default_model: Option<String>,
    secret: Option<String>,
    supports_websockets: Option<String>,
    set_as_default: Option<String>,
}

#[derive(Deserialize)]
struct SetDefaultForm {
    provider_id: String,
    model: Option<String>,
}

#[derive(Deserialize)]
struct DisconnectForm {
    provider_id: String,
}

#[derive(Debug, Deserialize)]
struct ThreadEventsQuery {
    thread_id: String,
}

fn provider_web_router(state: WebUiState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/settings", get(settings_page))
        .route("/settings/custom-provider", get(custom_provider_page))
        .route("/providers/dashboard", get(dashboard_partial))
        .route("/threads/panel", get(thread_browser_panel))
        .route("/threads/events", get(thread_events))
        .route("/threads/prompt", post(submit_prompt))
        .route("/providers/curated/connect", post(connect_curated))
        .route("/providers/custom/connect", post(connect_custom))
        .route("/providers/select-model", post(select_model))
        .route("/providers/disconnect", post(disconnect_provider))
        .route("/healthz", get(healthz))
        .with_state(state)
}

async fn healthz() -> StatusCode {
    StatusCode::OK
}

async fn index(State(state): State<WebUiState>) -> Response {
    match load_dashboard_state(&state).await {
        Ok(dashboard) => html_response(StatusCode::OK, render::render_page(&dashboard, None)),
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            render::render_failure_page(
                &state.codex_home.as_path().display().to_string(),
                &err.to_string(),
            ),
        ),
    }
}

async fn settings_page(State(state): State<WebUiState>) -> Response {
    match load_dashboard_state(&state).await {
        Ok(dashboard) => html_response(
            StatusCode::OK,
            render::render_settings_page(&dashboard, None),
        ),
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            render::render_failure_page(
                &state.codex_home.as_path().display().to_string(),
                &err.to_string(),
            ),
        ),
    }
}

async fn custom_provider_page(State(state): State<WebUiState>) -> Response {
    match load_dashboard_state(&state).await {
        Ok(dashboard) => html_response(
            StatusCode::OK,
            render::render_custom_provider_page(&dashboard, None),
        ),
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            render::render_failure_page(
                &state.codex_home.as_path().display().to_string(),
                &err.to_string(),
            ),
        ),
    }
}

async fn dashboard_partial(State(state): State<WebUiState>) -> Response {
    render_dashboard_response(state, None).await
}

async fn thread_browser_panel(
    State(state): State<WebUiState>,
    Query(query): Query<ThreadPanelQuery>,
) -> Response {
    match load_dashboard_state_with_selected_thread(&state, query.selected_thread_id.as_deref())
        .await
    {
        Ok(dashboard) => {
            if let Some(thread) = &dashboard.thread_browser.selected_thread {
                let total_items: usize = thread.turns.iter().map(|t| t.items.len()).sum();
                tracing::warn!(
                    thread_id = %thread.id,
                    turns = thread.turns.len(),
                    items = total_items,
                    is_active = thread.is_active,
                    status = %thread.status,
                    "thread_browser_panel rendering thread"
                );
                for (ti, turn) in thread.turns.iter().enumerate() {
                    for (ii, item) in turn.items.iter().enumerate() {
                        tracing::warn!(
                            turn = ti,
                            item = ii,
                            kind = %item.kind,
                            tone = ?item.tone,
                            body_len = item.body.len(),
                            body_preview = %item.body.chars().take(120).collect::<String>(),
                            "thread item detail"
                        );
                    }
                }
            } else {
                tracing::warn!("thread_browser_panel: no selected thread found");
            }
            html_response(
                StatusCode::OK,
                render::render_thread_browser(&dashboard.thread_browser),
            )
        }
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            render::render_thread_browser_failure(&err.to_string()),
        ),
    }
}

async fn thread_events(
    State(state): State<WebUiState>,
    Query(query): Query<ThreadEventsQuery>,
) -> Response {
    let thread_id = match normalized_required(query.thread_id, "thread_id") {
        Ok(thread_id) => thread_id,
        Err(err) => return (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
    };
    let Some(receiver) = state.live_updates.subscribe(&thread_id).await else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let stream = futures::stream::unfold(
        (receiver, thread_id, true),
        |(mut receiver, thread_id, send_initial_refresh)| async move {
            if send_initial_refresh {
                return Some((
                    Ok::<_, Infallible>(thread_sse_event(
                        &thread_id,
                        ThreadLiveUpdateEvent::Refresh,
                    )),
                    (receiver, thread_id, false),
                ));
            }

            match receiver.recv().await {
                Ok(event) => Some((
                    Ok(thread_sse_event(&thread_id, event)),
                    (receiver, thread_id, false),
                )),
                Err(broadcast::error::RecvError::Lagged(_)) => Some((
                    Ok(thread_sse_event(&thread_id, ThreadLiveUpdateEvent::Refresh)),
                    (receiver, thread_id, false),
                )),
                Err(broadcast::error::RecvError::Closed) => None,
            }
        },
    );

    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

fn thread_sse_event(thread_id: &str, event: ThreadLiveUpdateEvent) -> Event {
    match event {
        ThreadLiveUpdateEvent::Refresh => Event::default()
            .event("thread-refresh")
            .data(thread_id.to_string()),
        ThreadLiveUpdateEvent::Delta(delta) => Event::default().event("thread-delta").data(delta),
        ThreadLiveUpdateEvent::Thinking(delta) => {
            Event::default().event("thread-thinking").data(delta)
        }
        ThreadLiveUpdateEvent::Error(message) => {
            Event::default().event("thread-error").data(message)
        }
        ThreadLiveUpdateEvent::Completed => Event::default()
            .event("thread-complete")
            .data(thread_id.to_string()),
    }
}

async fn submit_prompt(
    State(state): State<WebUiState>,
    headers: HeaderMap,
    Form(form): Form<ThreadPromptForm>,
) -> Response {
    let fallback_selected_thread_id = normalized_optional(form.thread_id.clone());
    let config = match Config::load_default_with_cli_overrides_for_codex_home(
        state.codex_home.clone().to_path_buf(),
        Vec::new(),
    )
    .await
    {
        Ok(config) => config,
        Err(err) => {
            return render_chat_response_with_selection(
                state,
                Some(FlashMessage::error(
                    "Prompt submit failed",
                    format!("failed to load Codex config: {err}"),
                )),
                fallback_selected_thread_id.as_deref(),
            )
            .await;
        }
    };

    let wants_json = headers
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"));

    let (selected_thread_id, flash) =
        match start_thread_prompt(&state.codex_home, &state.arg0_paths, &config, form).await {
            Ok(pending_prompt) => {
                let outcome = pending_prompt.outcome().clone();
                let _ = state.live_updates.spawn_prompt(pending_prompt).await;
                if wants_json {
                    return (
                        StatusCode::OK,
                        Json(serde_json::json!({ "thread_id": outcome.thread_id })),
                    )
                        .into_response();
                }
                (Some(outcome.thread_id), None)
            }
            Err(err) => (
                fallback_selected_thread_id,
                Some(FlashMessage::error("Prompt submit failed", err.to_string())),
            ),
        };

    render_chat_response_with_selection(state, flash, selected_thread_id.as_deref()).await
}

async fn connect_curated(
    State(state): State<WebUiState>,
    Form(form): Form<CuratedConnectForm>,
) -> Response {
    let state_for_update = state.clone();
    let flash = match task::spawn_blocking(move || -> Result<FlashMessage> {
        let request = curated_connect_request(form)?;
        let provider_id = match &request.target {
            ProviderConnectTarget::Curated { lookup } => lookup.clone(),
            ProviderConnectTarget::Custom(_) => {
                unreachable!("curated form should map to curated target")
            }
        };
        state_for_update
            .manager()
            .connect(request)
            .with_context(|| format!("failed to connect provider `{provider_id}`"))?;
        Ok(FlashMessage::success(
            "Provider connected",
            format!("{provider_id} is now available in your Codex config."),
        ))
    })
    .await
    {
        Ok(Ok(flash)) => flash,
        Ok(Err(err)) => FlashMessage::error("Provider connect failed", err.to_string()),
        Err(err) => FlashMessage::error(
            "Provider connect failed",
            format!("provider connect task panicked: {err}"),
        ),
    };

    render_dashboard_response(state, Some(flash)).await
}

async fn connect_custom(
    State(state): State<WebUiState>,
    Form(form): Form<CustomConnectForm>,
) -> Response {
    let state_for_update = state.clone();
    let flash = match task::spawn_blocking(move || -> Result<FlashMessage> {
        let request = custom_connect_request(form)?;
        let provider_id = match &request.target {
            ProviderConnectTarget::Custom(definition) => definition.provider_id.clone(),
            ProviderConnectTarget::Curated { .. } => {
                unreachable!("custom form should map to custom target")
            }
        };
        state_for_update
            .manager()
            .connect(request)
            .with_context(|| format!("failed to connect custom provider `{provider_id}`"))?;
        Ok(FlashMessage::success(
            "Custom provider saved",
            format!("{provider_id} was written to your Codex config."),
        ))
    })
    .await
    {
        Ok(Ok(flash)) => flash,
        Ok(Err(err)) => FlashMessage::error("Custom provider failed", err.to_string()),
        Err(err) => FlashMessage::error(
            "Custom provider failed",
            format!("custom provider task panicked: {err}"),
        ),
    };

    render_dashboard_response(state, Some(flash)).await
}

async fn select_model(
    State(state): State<WebUiState>,
    Form(form): Form<SetDefaultForm>,
) -> Response {
    let state_for_update = state.clone();
    let flash = match task::spawn_blocking(move || -> Result<FlashMessage> {
        let provider_id = normalized_required(form.provider_id, "provider_id")?;
        let model = normalized_optional(form.model);
        state_for_update
            .manager()
            .set_default(&provider_id, model.clone())
            .with_context(|| format!("failed to select model from `{provider_id}`"))?;
        let message = match model {
            Some(model) => {
                format!("Switched to {provider_id} with model `{model}`.")
            }
            None => format!("Switched to {provider_id}."),
        };
        Ok(FlashMessage::success("Provider switched", message))
    })
    .await
    {
        Ok(Ok(flash)) => flash,
        Ok(Err(err)) => FlashMessage::error("Model selection failed", err.to_string()),
        Err(err) => FlashMessage::error(
            "Model selection failed",
            format!("model selection task panicked: {err}"),
        ),
    };

    render_dashboard_response(state, Some(flash)).await
}

async fn disconnect_provider(
    State(state): State<WebUiState>,
    Form(form): Form<DisconnectForm>,
) -> Response {
    let state_for_update = state.clone();
    let flash = match task::spawn_blocking(move || -> Result<FlashMessage> {
        let provider_id = normalized_required(form.provider_id, "provider_id")?;
        let result = state_for_update
            .manager()
            .disconnect(&provider_id)
            .with_context(|| format!("failed to disconnect provider `{provider_id}`"))?;
        let message = format!(
            "Removed config: {}. Removed stored secret: {}.",
            result.removed_from_config, result.removed_secret
        );
        Ok(FlashMessage::success("Provider disconnected", message))
    })
    .await
    {
        Ok(Ok(flash)) => flash,
        Ok(Err(err)) => FlashMessage::error("Disconnect failed", err.to_string()),
        Err(err) => FlashMessage::error(
            "Disconnect failed",
            format!("disconnect task panicked: {err}"),
        ),
    };

    render_dashboard_response(state, Some(flash)).await
}

async fn render_dashboard_response(state: WebUiState, flash: Option<FlashMessage>) -> Response {
    render_dashboard_response_with_selection(state, flash, None).await
}

async fn render_chat_response_with_selection(
    state: WebUiState,
    flash: Option<FlashMessage>,
    selected_thread_id: Option<&str>,
) -> Response {
    match load_dashboard_state_with_selected_thread(&state, selected_thread_id).await {
        Ok(dashboard) => html_response(
            StatusCode::OK,
            render::render_chat_home(&dashboard, flash.as_ref()),
        ),
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            render::render_chat_failure(&err.to_string()),
        ),
    }
}

async fn render_dashboard_response_with_selection(
    state: WebUiState,
    flash: Option<FlashMessage>,
    selected_thread_id: Option<&str>,
) -> Response {
    match load_dashboard_state_with_selected_thread(&state, selected_thread_id).await {
        Ok(dashboard) => html_response(
            StatusCode::OK,
            render::render_dashboard(&dashboard, flash.as_ref()),
        ),
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            render::render_failure_dashboard(&err.to_string()),
        ),
    }
}

fn html_response(status: StatusCode, body: String) -> Response {
    (status, Html(body)).into_response()
}

async fn load_dashboard_state(state: &WebUiState) -> Result<DashboardState> {
    load_dashboard_state_with_selected_thread(state, None).await
}

async fn load_dashboard_state_with_selected_thread(
    state: &WebUiState,
    selected_thread_id: Option<&str>,
) -> Result<DashboardState> {
    let config = Config::load_default_with_cli_overrides_for_codex_home(
        state.codex_home.clone().to_path_buf(),
        Vec::new(),
    )
    .await
    .context("failed to load Codex config")?;
    let mut thread_browser = load_thread_browser_state(
        &state.codex_home,
        &state.arg0_paths,
        &config,
        selected_thread_id,
    )
    .await
    .context("failed to load thread browser state")?;
    thread_browser.has_live_updates = match thread_browser.selected_thread.as_ref() {
        Some(thread) if thread.is_active => state.live_updates.has_thread(&thread.id).await,
        _ => false,
    };
    let codex_home = state.codex_home.clone();

    task::spawn_blocking(move || build_dashboard_state(config, codex_home, thread_browser))
        .await
        .context("provider dashboard task panicked")?
}

fn build_dashboard_state(
    config: Config,
    codex_home: AbsolutePathBuf,
    thread_browser: ThreadBrowserState,
) -> Result<DashboardState> {
    let manager = ProviderConnectionManager::from_codex_home(codex_home.clone());
    let snapshot = read_user_provider_config_snapshot(manager.config_path().as_path())?;
    let current_provider_id = snapshot
        .selected_provider_id
        .clone()
        .unwrap_or_else(|| config.model_provider_id.clone());
    let current_model = snapshot
        .selected_model
        .clone()
        .or_else(|| config.model.clone());

    Ok(DashboardState {
        codex_home: codex_home.as_path().display().to_string(),
        config_path: manager.config_path().display().to_string(),
        current_provider_id: current_provider_id.clone(),
        current_model: current_model.clone(),
        providers: collect_provider_cards(
            &config,
            &manager,
            &snapshot,
            &current_provider_id,
            current_model.as_deref(),
        )?,
        thread_browser,
    })
}

fn collect_provider_cards(
    config: &Config,
    provider_connection_manager: &ProviderConnectionManager,
    snapshot: &UserProviderConfigSnapshot,
    current_provider_id: &str,
    current_model: Option<&str>,
) -> Result<Vec<ProviderCard>> {
    let curated_catalog = curated_provider_catalog();
    let curated_by_id = curated_catalog
        .iter()
        .map(|descriptor| (descriptor.id.clone(), descriptor.clone()))
        .collect::<HashMap<String, _>>();

    let mut ordered_ids = curated_catalog
        .iter()
        .map(|descriptor| descriptor.id.clone())
        .collect::<Vec<_>>();
    let mut extra_ids = config
        .model_providers
        .keys()
        .filter(|id| !curated_by_id.contains_key(*id))
        .cloned()
        .collect::<Vec<_>>();
    extra_ids.sort();
    ordered_ids.extend(extra_ids);

    ordered_ids
        .into_iter()
        .map(|provider_id| {
            build_provider_card(
                &provider_id,
                config,
                &snapshot.configured_provider_ids,
                &curated_by_id,
                provider_connection_manager,
                current_provider_id,
                current_model,
            )
        })
        .collect()
}

fn build_provider_card(
    provider_id: &str,
    config: &Config,
    configured_provider_ids: &HashSet<String>,
    curated_by_id: &HashMap<String, codex_provider_connect::ProviderDescriptor>,
    provider_connection_manager: &ProviderConnectionManager,
    current_provider_id: &str,
    current_model: Option<&str>,
) -> Result<ProviderCard> {
    let config_info = config.model_providers.get(provider_id).cloned();
    let curated = curated_by_id.get(provider_id);

    let (
        display_name,
        aliases,
        auth_kind,
        env_key,
        env_key_instructions,
        endpoints,
        preferred_wire_api,
    ) = if let Some(info) = config_info.as_ref() {
        (
            if info.name.is_empty() {
                curated
                    .map(|descriptor| descriptor.display_name.clone())
                    .unwrap_or_else(|| provider_id.to_string())
            } else {
                info.name.clone()
            },
            curated
                .map(|descriptor| descriptor.aliases.clone())
                .unwrap_or_default(),
            curated
                .map(|descriptor| web_auth_kind_from_descriptor(descriptor.auth_kind))
                .unwrap_or_else(|| web_auth_kind_from_info(info)),
            info.env_key
                .clone()
                .or_else(|| curated.and_then(|descriptor| descriptor.env_key.clone())),
            info.env_key_instructions
                .clone()
                .or_else(|| curated.and_then(|descriptor| descriptor.env_key_instructions.clone())),
            curated
                .map(|descriptor| merged_curated_provider_endpoint_cards(descriptor, Some(info)))
                .unwrap_or_else(|| {
                    vec![ProviderEndpointCard {
                        wire_api: info.wire_api,
                        base_url: info.base_url.clone(),
                        supports_websockets: info.supports_websockets,
                    }]
                }),
            info.wire_api,
        )
    } else if let Some(descriptor) = curated {
        (
            descriptor.display_name.clone(),
            descriptor.aliases.clone(),
            web_auth_kind_from_descriptor(descriptor.auth_kind),
            descriptor.env_key.clone(),
            descriptor.env_key_instructions.clone(),
            merged_curated_provider_endpoint_cards(descriptor, None),
            resolve_preferred_wire_api(&descriptor.id, &descriptor.endpoints, None).with_context(
                || format!("failed to resolve preferred wire API for `{provider_id}`"),
            )?,
        )
    } else {
        bail!("provider `{provider_id}` not found")
    };

    let has_stored_secret = provider_connection_manager
        .secret_store()
        .get(provider_id)
        .with_context(|| format!("failed to read secret state for `{provider_id}`"))?
        .is_some();

    Ok(ProviderCard {
        id: provider_id.to_string(),
        display_name,
        aliases,
        auth_kind,
        env_key,
        env_key_instructions,
        endpoints,
        is_curated: curated.is_some(),
        is_configured: configured_provider_ids.contains(provider_id),
        is_current: current_provider_id == provider_id,
        current_model: (current_provider_id == provider_id)
            .then(|| current_model.map(ToOwned::to_owned))
            .flatten(),
        has_stored_secret,
        preferred_wire_api,
        known_models: known_models_for_provider(provider_id),
    })
}

/// Returns a curated list of the most relevant current models for known providers.
fn known_models_for_provider(provider_id: &str) -> Vec<&'static str> {
    match provider_id {
        "openai" => vec!["gpt-5.5", "gpt-5.4", "gpt-5.4-mini", "gpt-5.4-nano"],
        "anthropic" => vec!["claude-opus-4-7", "claude-sonnet-4-6", "claude-haiku-4-5"],
        "deepseek" => vec!["deepseek-v4-pro", "deepseek-v4-flash"],
        "groq" => vec![
            "llama-3.3-70b-versatile",
            "llama-3.1-8b-instant",
            "openai/gpt-oss-120b",
            "openai/gpt-oss-20b",
        ],
        "openrouter" => vec![
            "openai/gpt-5.5",
            "anthropic/claude-opus-4-7",
            "anthropic/claude-sonnet-4-6",
            "deepseek/deepseek-v4-pro",
        ],
        "zai" => vec![
            "glm-5.1",
            "glm-5",
            "glm-5-turbo",
            "glm-4.7",
            "glm-4.7-flash",
        ],
        _ => vec![],
    }
}

fn merged_curated_provider_endpoint_cards(
    descriptor: &codex_provider_connect::ProviderDescriptor,
    configured_info: Option<&ModelProviderInfo>,
) -> Vec<ProviderEndpointCard> {
    let configured_wire_api = configured_info.map(|info| info.wire_api);
    let mut selected = Vec::new();
    let mut remaining = Vec::new();

    for endpoint in &descriptor.endpoints {
        let is_selected = configured_wire_api == Some(endpoint.wire_api);
        let card = ProviderEndpointCard {
            wire_api: endpoint.wire_api,
            base_url: if is_selected {
                configured_info
                    .and_then(|info| info.base_url.clone())
                    .or_else(|| endpoint.base_url.clone())
            } else {
                endpoint.base_url.clone()
            },
            supports_websockets: if is_selected {
                configured_info
                    .map(|info| info.supports_websockets)
                    .unwrap_or(endpoint.supports_websockets)
            } else {
                endpoint.supports_websockets
            },
        };

        if is_selected {
            selected.push(card);
        } else {
            remaining.push(card);
        }
    }

    if selected.is_empty()
        && let Some(info) = configured_info
    {
        selected.push(ProviderEndpointCard {
            wire_api: info.wire_api,
            base_url: info.base_url.clone(),
            supports_websockets: info.supports_websockets,
        });
    }

    selected.extend(remaining);
    selected
}

fn web_auth_kind_from_descriptor(auth_kind: ProviderAuthKind) -> WebAuthKind {
    match auth_kind {
        ProviderAuthKind::ManagedOpenAi => WebAuthKind::ManagedOpenAi,
        ProviderAuthKind::ApiKey => WebAuthKind::ApiKey,
        ProviderAuthKind::None => WebAuthKind::None,
    }
}

fn web_auth_kind_from_info(info: &ModelProviderInfo) -> WebAuthKind {
    if info.requires_openai_auth {
        WebAuthKind::ManagedOpenAi
    } else if info.aws.is_some() {
        WebAuthKind::Aws
    } else if info.env_key.is_some()
        || info.experimental_bearer_token.is_some()
        || info.auth.is_some()
    {
        WebAuthKind::ApiKey
    } else {
        WebAuthKind::None
    }
}

fn read_user_provider_config_snapshot(config_path: &Path) -> Result<UserProviderConfigSnapshot> {
    let contents = match fs::read_to_string(config_path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(UserProviderConfigSnapshot::default());
        }
        Err(err) => {
            return Err(err).with_context(|| {
                format!(
                    "failed to read user provider config from {}",
                    config_path.display()
                )
            });
        }
    };

    let value: TomlValue = toml::from_str(&contents).with_context(|| {
        format!(
            "failed to parse user provider config from {}",
            config_path.display()
        )
    })?;

    Ok(UserProviderConfigSnapshot {
        configured_provider_ids: value
            .get("model_providers")
            .and_then(TomlValue::as_table)
            .map(|providers| providers.keys().cloned().collect())
            .unwrap_or_default(),
        selected_provider_id: value
            .get("model_provider")
            .and_then(TomlValue::as_str)
            .map(ToOwned::to_owned),
        selected_model: value
            .get("model")
            .and_then(TomlValue::as_str)
            .map(ToOwned::to_owned),
    })
}

fn curated_connect_request(form: CuratedConnectForm) -> Result<ConnectProviderRequest> {
    let provider_id = normalized_required(form.provider_id, "provider_id")?;
    Ok(ConnectProviderRequest {
        target: ProviderConnectTarget::Curated {
            lookup: provider_id,
        },
        wire_api: parse_optional_wire_api(form.wire_api)?,
        base_url_override: normalized_optional(form.base_url),
        default_model: normalized_optional(form.default_model),
        set_as_default: checkbox_checked(form.set_as_default),
        secret: normalized_optional(form.secret).map(|value| ProviderSecret::ApiKey { value }),
    })
}

fn custom_connect_request(form: CustomConnectForm) -> Result<ConnectProviderRequest> {
    let provider_id = normalized_required(form.provider_id, "provider_id")?;
    let display_name = normalized_required(form.display_name, "display_name")?;
    let base_url = normalized_required(form.base_url, "base_url")?;
    let wire_api = parse_required_wire_api(form.wire_api)?;
    let uses_api_key = form.auth_kind.trim() == "api_key";
    let auth = match form.auth_kind.trim() {
        "api_key" => CustomProviderAuth::ApiKey {
            env_key: normalized_optional(form.env_key),
            env_key_instructions: normalized_optional(form.env_key_instructions),
        },
        "none" => CustomProviderAuth::None,
        other => bail!("unsupported auth kind `{other}`"),
    };

    Ok(ConnectProviderRequest {
        target: ProviderConnectTarget::Custom(CustomProviderDefinition {
            provider_id,
            display_name,
            auth,
            endpoints: vec![ProviderEndpoint {
                wire_api,
                base_url: Some(base_url),
                supports_websockets: checkbox_checked(form.supports_websockets),
            }],
        }),
        wire_api: None,
        base_url_override: None,
        default_model: normalized_optional(form.default_model),
        set_as_default: checkbox_checked(form.set_as_default),
        secret: if uses_api_key {
            normalized_optional(form.secret).map(|value| ProviderSecret::ApiKey { value })
        } else {
            None
        },
    })
}

fn parse_optional_wire_api(value: Option<String>) -> Result<Option<WireApi>> {
    normalized_optional(value)
        .map(parse_required_wire_api)
        .transpose()
}

fn parse_required_wire_api(value: String) -> Result<WireApi> {
    match value.trim() {
        "responses" => Ok(WireApi::Responses),
        "anthropic-messages" => Ok(WireApi::AnthropicMessages),
        "openai-chat-completions" => Ok(WireApi::OpenAiChatCompletions),
        other => bail!("unsupported wire API `{other}`"),
    }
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

fn checkbox_checked(value: Option<String>) -> bool {
    value.is_some()
}

fn resolve_codex_home(codex_home: Option<PathBuf>) -> Result<AbsolutePathBuf> {
    match codex_home {
        Some(path) => {
            let path = if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .context("failed to resolve current directory for relative --codex-home")?
                    .join(path)
            };
            AbsolutePathBuf::from_absolute_path(path)
                .context("failed to resolve --codex-home as an absolute path")
        }
        None => find_codex_home().context("failed to locate CODEX_HOME"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_provider_connect::ProviderSecret;
    use pretty_assertions::assert_eq;
    use tempfile::tempdir;

    #[test]
    fn custom_connect_request_maps_api_key_auth() {
        let request = custom_connect_request(CustomConnectForm {
            provider_id: "lab".to_string(),
            display_name: "Lab".to_string(),
            base_url: "https://lab.example/v1".to_string(),
            wire_api: "anthropic-messages".to_string(),
            auth_kind: "api_key".to_string(),
            env_key: Some("LAB_API_KEY".to_string()),
            env_key_instructions: Some("Export LAB_API_KEY".to_string()),
            default_model: Some("lab-sonnet".to_string()),
            secret: Some("secret-value".to_string()),
            supports_websockets: Some("on".to_string()),
            set_as_default: Some("on".to_string()),
        })
        .expect("custom request");

        assert_eq!(
            request,
            ConnectProviderRequest {
                target: ProviderConnectTarget::Custom(CustomProviderDefinition {
                    provider_id: "lab".to_string(),
                    display_name: "Lab".to_string(),
                    auth: CustomProviderAuth::ApiKey {
                        env_key: Some("LAB_API_KEY".to_string()),
                        env_key_instructions: Some("Export LAB_API_KEY".to_string()),
                    },
                    endpoints: vec![ProviderEndpoint {
                        wire_api: WireApi::AnthropicMessages,
                        base_url: Some("https://lab.example/v1".to_string()),
                        supports_websockets: true,
                    }],
                }),
                wire_api: None,
                base_url_override: None,
                default_model: Some("lab-sonnet".to_string()),
                set_as_default: true,
                secret: Some(ProviderSecret::ApiKey {
                    value: "secret-value".to_string(),
                }),
            }
        );
    }

    #[tokio::test]
    async fn dashboard_renders_current_default_provider() {
        let temp_dir = tempdir().expect("temp dir");
        let codex_home =
            AbsolutePathBuf::from_absolute_path(temp_dir.path()).expect("absolute temp codex home");
        let manager = ProviderConnectionManager::from_codex_home(codex_home.clone());
        manager
            .connect(ConnectProviderRequest {
                target: ProviderConnectTarget::Curated {
                    lookup: "deepseek".to_string(),
                },
                wire_api: None,
                base_url_override: None,
                default_model: Some("deepseek-chat".to_string()),
                set_as_default: true,
                secret: Some(ProviderSecret::ApiKey {
                    value: "top-secret".to_string(),
                }),
            })
            .expect("connect deepseek");

        let config = Config::load_default_with_cli_overrides_for_codex_home(
            codex_home.clone().to_path_buf(),
            Vec::new(),
        )
        .await
        .expect("load config");
        let dashboard = build_dashboard_state(config, codex_home, ThreadBrowserState::default())
            .expect("build dashboard");
        let html = render::render_dashboard(&dashboard, None);

        assert_eq!(dashboard.current_provider_id, "deepseek");
        assert!(html.contains("DeepSeek"));
        assert!(html.contains("deepseek"));
        assert!(html.contains("Secret"));
        assert!(html.contains("anthropic-messages"));
        assert!(html.contains("openai-chat-completions"));
        assert!(html.contains("option value=\"anthropic-messages\" selected"));
    }
}
