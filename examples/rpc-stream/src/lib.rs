//! JSON-RPC results streamed as server-sent events with `turul-rpc`: `count` sends progress and then its result, and
//! `watch` sends progress until its client leaves or the server shuts down.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_core::Stream;
use serde_json::json;
use turul_http::Acceptor;
use turul_http::hyper::{Config, Server};
use turul_http::prelude::*;
use turul_rpc::r#async::ToJsonRpcError;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::error::JsonRpcErrorObject;
use turul_rpc::{
    JsonRpcFrame, JsonRpcMessage, RequestId, RequestParams, SessionContext,
    StreamingJsonRpcDispatcher, StreamingJsonRpcHandler,
};
use turul_rt::prelude::*;
use turul_sse::{Event, EventStream, StreamConfig};

#[derive(Debug, thiserror::Error)]
#[error("unknown method")]
pub struct Unknown;

impl ToJsonRpcError for Unknown {
    fn to_error_object(&self) -> JsonRpcErrorObject {
        JsonRpcErrorObject::method_not_found("unknown")
    }
}

type Frame = Result<JsonRpcFrame, Unknown>;

/// Progress `1..last`, then the result. `watch` has no last.
struct Frames {
    id: RequestId,
    sent: u64,
    last: Option<u64>,
}

impl Stream for Frames {
    type Item = Frame;

    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Frame>> {
        if self.last.is_some_and(|last| self.sent == last) {
            return Poll::Ready(None);
        }
        self.sent += 1;
        // Progress is a notification, which has no id; only the result answers the request.
        Poll::Ready(Some(Ok(if self.last == Some(self.sent) {
            JsonRpcFrame::FinalResult {
                request_id: self.id.clone(),
                result: json!("done"),
            }
        } else {
            JsonRpcFrame::Notification {
                method: "progress".into(),
                params: Some(json!({ "step": self.sent })),
            }
        })))
    }
}

struct Streams;

#[async_trait]
impl StreamingJsonRpcHandler for Streams {
    type Error = Unknown;

    async fn handle_streaming(
        &self,
        method: &str,
        _params: Option<RequestParams>,
        _session: Option<SessionContext>,
        id: RequestId,
    ) -> Pin<Box<dyn Stream<Item = Frame> + Send>> {
        Box::pin(Frames {
            id,
            sent: 0,
            last: (method == "count").then_some(4),
        })
    }
}

/// `count` and `watch`.
pub fn streams() -> StreamingJsonRpcDispatcher<Unknown> {
    let mut streams = StreamingJsonRpcDispatcher::new();
    for method in ["count", "watch"] {
        streams.register_streaming_method(method.to_owned(), Streams);
    }
    streams
}

/// Serves `streams` on `listener`, which may be a `TlsListener`. Both configurations have defaults.
pub fn serve(
    listener: impl Acceptor,
    streams: StreamingJsonRpcDispatcher<Unknown>,
    config: Config,
    stream: StreamConfig,
) -> std::io::Result<Server> {
    let streams = Arc::new(streams);
    let handler = move |request, cx| answer(Arc::clone(&streams), stream, request, cx);
    Server::builder()
        .listener(listener)
        .handler(handler)
        .config(config)
        .build()
}

async fn answer(
    streams: Arc<StreamingJsonRpcDispatcher<Unknown>>,
    stream: StreamConfig,
    request: Request<Body>,
    cx: HttpRequestContext,
) -> Response<Body> {
    let body = request.into_body().collect(64 * 1024).await.ok();
    let message = body
        .as_deref()
        .and_then(|body| std::str::from_utf8(body).ok())
        .and_then(|body| parse_json_rpc_message(body).ok());
    let Some(JsonRpcMessage::Request(message)) = message else {
        return status(StatusCode::BAD_REQUEST);
    };
    // snippet:begin sse
    // Asked before the method runs, so a refusal leaves nothing done.
    if cx.reserve_stream().is_err() {
        return status(StatusCode::SERVICE_UNAVAILABLE);
    }
    let mut frames = streams.handle_request_streaming(message, session()).await;
    let (events, response) = EventStream::response(stream, cx.shutdown());
    // On the request's scope: it ends when the response does, or when the client goes away.
    cx.spawn(async move {
        let runtime = RuntimeHandle::current();
        while let Some(frame) = poll_fn(|cx| frames.as_mut().poll_next(cx)).await {
            let event = Event {
                data: frame.to_json().to_string(),
                ..Event::default()
            };
            // Waits while the client is not keeping up.
            if events.send(&event).await.is_err() {
                return;
            }
            runtime
                .sleep_until(runtime.now() + Duration::from_millis(20))
                .await;
        }
    });
    // snippet:end sse
    response
}

/// `turul-rpc` asks for a session; this application keeps none.
fn session() -> SessionContext {
    SessionContext {
        session_id: String::new(),
        metadata: Default::default(),
        broadcaster: None,
        timestamp: 0,
        extensions: Default::default(),
    }
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}
