mod request;
mod stream;

use codex_api::ApiError;
use codex_api::Compression;
use codex_api::Provider;
use codex_api::RequestTelemetry;
use codex_api::ResponseStream;
use codex_api::ResponsesApiRequest;
use codex_api::SharedAuthProvider;
use codex_api::SseTelemetry;
use codex_api::build_session_headers;
use codex_client::HttpTransport;
use codex_client::Request;
use codex_client::RequestCompression;
use codex_client::StreamResponse;
use codex_client::TransportError;
use codex_client::run_with_retry;
use codex_model_provider_info::WireApi;
use http::HeaderMap;
use http::HeaderValue;
use http::Method;
use std::future::Future;
use std::sync::Arc;
use tokio::time::Instant;

pub use request::CompatToolDescriptor;
pub use request::CompatToolIndex;
pub use request::CompatToolKind;
pub use request::ConvertedCompatRequest;
pub use request::convert_request;
pub use stream::spawn_compat_stream;

pub struct ProviderCompatClient<T: HttpTransport> {
    transport: T,
    provider: Provider,
    auth: SharedAuthProvider,
    wire_api: WireApi,
    request_telemetry: Option<Arc<dyn RequestTelemetry>>,
    sse_telemetry: Option<Arc<dyn SseTelemetry>>,
}

#[derive(Default)]
pub struct ProviderCompatOptions {
    pub session_id: Option<String>,
    pub thread_id: Option<String>,
    pub extra_headers: HeaderMap,
    pub compression: Compression,
}

impl<T: HttpTransport> ProviderCompatClient<T> {
    pub fn new(
        transport: T,
        provider: Provider,
        auth: SharedAuthProvider,
        wire_api: WireApi,
    ) -> Self {
        Self {
            transport,
            provider,
            auth,
            wire_api,
            request_telemetry: None,
            sse_telemetry: None,
        }
    }

    pub fn with_telemetry(
        mut self,
        request: Option<Arc<dyn RequestTelemetry>>,
        sse: Option<Arc<dyn SseTelemetry>>,
    ) -> Self {
        self.request_telemetry = request;
        self.sse_telemetry = sse;
        self
    }

    pub async fn stream_request(
        &self,
        request: ResponsesApiRequest,
        options: ProviderCompatOptions,
    ) -> Result<ResponseStream, ApiError> {
        let converted = convert_request(self.wire_api, &request)?;
        let ProviderCompatOptions {
            session_id,
            thread_id,
            mut extra_headers,
            compression,
        } = options;
        if let Some(thread_id) = &thread_id
            && let Ok(value) = HeaderValue::from_str(thread_id)
        {
            extra_headers.insert("x-client-request-id", value);
        }
        extra_headers.extend(build_session_headers(session_id, thread_id));
        extra_headers.insert(
            http::header::ACCEPT,
            HeaderValue::from_static("text/event-stream"),
        );

        let request_compression = match compression {
            Compression::None => RequestCompression::None,
            Compression::Zstd => RequestCompression::Zstd,
        };

        let make_request = || {
            let mut req = self.provider.build_request(Method::POST, converted.path);
            req.headers.extend(extra_headers.clone());
            req = req.with_json(&converted.body);
            req.compression = request_compression;
            req
        };

        let stream_response = run_with_request_telemetry(
            self.provider.retry.to_policy(),
            self.request_telemetry.clone(),
            make_request,
            |req| {
                let auth = Arc::clone(&self.auth);
                let transport = &self.transport;
                async move {
                    let req = auth.apply_auth(req).await.map_err(TransportError::from)?;
                    transport.stream(req).await
                }
            },
        )
        .await?;

        Ok(spawn_compat_stream(
            stream_response,
            self.wire_api,
            converted.tool_index,
            self.provider.stream_idle_timeout,
            self.sse_telemetry.clone(),
        ))
    }
}

trait WithStatus {
    fn status(&self) -> http::StatusCode;
}

impl WithStatus for StreamResponse {
    fn status(&self) -> http::StatusCode {
        self.status
    }
}

async fn run_with_request_telemetry<T, F, Fut>(
    policy: codex_client::RetryPolicy,
    telemetry: Option<Arc<dyn RequestTelemetry>>,
    make_request: impl FnMut() -> Request,
    send: F,
) -> Result<T, TransportError>
where
    T: WithStatus,
    F: Clone + Fn(Request) -> Fut,
    Fut: Future<Output = Result<T, TransportError>>,
{
    run_with_retry(policy, make_request, move |req, attempt| {
        let telemetry = telemetry.clone();
        let send = send.clone();
        async move {
            let start = Instant::now();
            let result = send(req).await;
            if let Some(telemetry) = telemetry.as_ref() {
                let (status, err) = match &result {
                    Ok(response) => (Some(response.status()), None),
                    Err(err) => (transport_error_status(err), Some(err)),
                };
                telemetry.on_request(attempt, status, err, start.elapsed());
            }
            result
        }
    })
    .await
}

fn transport_error_status(err: &TransportError) -> Option<http::StatusCode> {
    match err {
        TransportError::Http { status, .. } => Some(*status),
        _ => None,
    }
}
