use http::{Method, Request, Response, StatusCode, Uri, header};
use turul_rt_core::{CancellationToken, Duration, RuntimeHandle};
use wasip2::http::types::{
    IncomingRequest, Method as WasiMethod, OutgoingResponse, ResponseOutparam, Scheme,
};

use super::{body, from_fields, to_fields};
use crate::race::unless;
use crate::{Body, Handler, Limits, RequestContext, RequestId};

/// What [`serve`] enforces itself. Everything else about the connection is the host's.
#[derive(Debug, Clone)]
pub struct ServeConfig {
    pub limits: Limits,
    /// Time allowed until the handler has produced its response head, after which the answer is 503. `None` waits for
    /// ever.
    pub request_timeout: Option<Duration>,
}

impl Default for ServeConfig {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            request_timeout: Some(Duration::from_secs(30)),
        }
    }
}

/// Answers one incoming request with `handler`. It completes once the response body has been written or abandoned, so a
/// streaming response lives as long as this does; what the handler spawned on its context is cancelled then.
pub async fn serve<H: Handler + ?Sized>(
    handler: &H,
    runtime: &RuntimeHandle,
    config: &ServeConfig,
    incoming: IncomingRequest,
    outparam: ResponseOutparam,
) {
    let scope = runtime.scope();
    let response = answer(handler, runtime, config, &scope, incoming).await;
    respond(response, outparam).await;
}

async fn answer<H: Handler + ?Sized>(
    handler: &H,
    runtime: &RuntimeHandle,
    config: &ServeConfig,
    scope: &turul_rt_core::TaskScope,
    incoming: IncomingRequest,
) -> Response<Body> {
    let Some((mut parts, declared)) = head(&incoming) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let max = config.limits.max_body_bytes;
    if declared.is_some_and(|length| length > max as u64) {
        return status(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let Ok(incoming_body) = incoming.consume() else {
        return status(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let (sender, request_body) = Body::channel(1, config.limits.max_frame_bytes);
    scope.spawn(body::read(
        incoming_body,
        sender,
        config.limits.max_frame_bytes,
    ));
    let deadline = config
        .request_timeout
        .map(|timeout| runtime.now() + timeout);
    let cx = RequestContext::new(
        RequestId(0),
        scope.handle(),
        CancellationToken::new(),
        deadline,
        None,
    );
    parts.extensions.clear();
    let request = Request::from_parts(parts, request_body.limited(max));
    let handled = handler.handle(request, cx);
    let response = match deadline {
        None => handled.await,
        Some(deadline) => match unless(runtime.sleep_until(deadline), handled).await {
            Some(response) => response,
            None => {
                scope.cancel();
                return status(StatusCode::SERVICE_UNAVAILABLE);
            }
        },
    };
    // A producer that failed its body before the head was sent is still answered with a status.
    if response
        .body()
        .failure_signal()
        .is_some_and(|failed| failed.is_cancelled())
    {
        return status(StatusCode::INTERNAL_SERVER_ERROR);
    }
    response
}

/// The request's head, and the body length it declares.
fn head(incoming: &IncomingRequest) -> Option<(http::request::Parts, Option<u64>)> {
    let method = match incoming.method() {
        WasiMethod::Get => Method::GET,
        WasiMethod::Head => Method::HEAD,
        WasiMethod::Post => Method::POST,
        WasiMethod::Put => Method::PUT,
        WasiMethod::Delete => Method::DELETE,
        WasiMethod::Connect => Method::CONNECT,
        WasiMethod::Options => Method::OPTIONS,
        WasiMethod::Trace => Method::TRACE,
        WasiMethod::Patch => Method::PATCH,
        WasiMethod::Other(other) => Method::from_bytes(other.as_bytes()).ok()?,
    };
    let mut uri =
        Uri::builder().path_and_query(incoming.path_with_query().as_deref().unwrap_or("/"));
    if let Some(authority) = incoming.authority() {
        let scheme = match incoming.scheme() {
            Some(Scheme::Https) => "https".to_owned(),
            Some(Scheme::Other(other)) => other,
            Some(Scheme::Http) | None => "http".to_owned(),
        };
        uri = uri.scheme(scheme.as_str()).authority(authority);
    }
    let headers = from_fields(&incoming.headers())?;
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok());
    let mut parts = Request::new(()).into_parts().0;
    parts.method = method;
    parts.uri = uri.build().ok()?;
    parts.headers = headers;
    Some((parts, declared))
}

fn status(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

async fn respond(response: Response<Body>, outparam: ResponseOutparam) {
    let (parts, response_body) = response.into_parts();
    let Some(headers) = to_fields(&parts.headers) else {
        return refuse(outparam);
    };
    let outgoing = OutgoingResponse::new(headers);
    if outgoing.set_status_code(parts.status.as_u16()).is_err() {
        return refuse(outparam);
    }
    let Ok(outgoing_body) = outgoing.body() else {
        return refuse(outparam);
    };
    ResponseOutparam::set(outparam, Ok(outgoing));
    // The head is sent: a failure now leaves the body incomplete, which is all the client can still be told.
    let _ = body::write(response_body, outgoing_body).await;
}

/// The handler's head is one the host will not send.
fn refuse(outparam: ResponseOutparam) {
    let response = OutgoingResponse::new(wasip2::http::types::Fields::new());
    let _ = response.set_status_code(StatusCode::INTERNAL_SERVER_ERROR.as_u16());
    ResponseOutparam::set(outparam, Ok(response));
}
