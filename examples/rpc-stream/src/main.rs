//! Streamed JSON-RPC results, by `turul-rpc`, sent as server-sent events. `count` sends progress and then its result;
//! `watch` sends progress until its client leaves or the server shuts down. They run first with no configuration, then
//! over TLS with a limit on streams and a shorter keep-alive.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_core::Stream;
use futures_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use futures_rustls::rustls::{self, RootCertStore, crypto};
use http_body::Body as _;
use serde_json::{Value, json};
use turul_http::http::header::{CONTENT_TYPE, HeaderValue};
use turul_http::hyper::{Client, Config, Server};
use turul_http::prelude::*;
use turul_http::tls::{TlsConnector, TlsListener};
use turul_rpc::r#async::ToJsonRpcError;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::error::JsonRpcErrorObject;
use turul_rpc::{
    JsonRpcFrame, JsonRpcMessage, RequestId, RequestParams, SessionContext,
    StreamingJsonRpcDispatcher, StreamingJsonRpcHandler,
};
use turul_rt::prelude::*;
use turul_sse::{Decoder, Event, EventStream, Item, StreamConfig};

#[derive(Debug)]
struct Unknown;

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unknown method")
    }
}

impl std::error::Error for Unknown {}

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

/// Counts the producers that are running, so that one is seen to stop.
#[derive(Clone, Default)]
struct Producing(Arc<AtomicUsize>);

struct One(Producing);

impl Drop for One {
    fn drop(&mut self) {
        (self.0).0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Service {
    streams: StreamingJsonRpcDispatcher<Unknown>,
    stream_config: StreamConfig,
    producing: Producing,
}

async fn serve(
    service: Arc<Service>,
    request: Request<Body>,
    cx: HttpRequestContext,
) -> Response<Body> {
    let Ok(body) = request.into_body().collect(64 * 1024).await else {
        return status(StatusCode::BAD_REQUEST);
    };
    let Ok(body) = std::str::from_utf8(&body) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let Ok(JsonRpcMessage::Request(message)) = parse_json_rpc_message(body) else {
        return status(StatusCode::BAD_REQUEST);
    };
    // snippet:begin sse
    // Asked before the method runs, so a refusal leaves nothing done.
    if cx.reserve_stream().is_err() {
        return status(StatusCode::SERVICE_UNAVAILABLE);
    }
    let session = SessionContext {
        session_id: String::new(),
        metadata: Default::default(),
        broadcaster: None,
        timestamp: 0,
        extensions: Default::default(),
    };
    let mut frames = service
        .streams
        .handle_request_streaming(message, session)
        .await;
    let (events, body) = EventStream::channel(service.stream_config, cx.shutdown());
    service.producing.0.fetch_add(1, Ordering::SeqCst);
    let running = One(service.producing.clone());
    // On the request's scope: it ends when the response does, or when the client goes away.
    cx.spawn(async move {
        let _running = running;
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
    let mut response = Response::new(body);
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    // snippet:end sse
    response
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}

type Error = Box<dyn std::error::Error>;

fn service(stream_config: StreamConfig, producing: &Producing) -> Arc<Service> {
    let mut streams = StreamingJsonRpcDispatcher::new();
    for method in ["count", "watch"] {
        streams.register_streaming_method(method.to_owned(), Streams);
    }
    Arc::new(Service {
        streams,
        stream_config,
        producing: producing.clone(),
    })
}

async fn call(client: &impl HttpClient, url: &str, method: &str) -> Result<Response<Body>, Error> {
    let message: Value = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
    let request = Request::builder()
        .method(Method::POST)
        .uri(url)
        .body(Body::from(message.to_string()))?;
    Ok(client.send(request, SendOptions::default()).await?)
}

/// The data of the next events, empty at the end of the stream. Keep-alive comments are passed over.
async fn next(body: &mut Body, decoder: &mut Decoder) -> Result<Vec<String>, Error> {
    let mut events = Vec::new();
    while events.is_empty() {
        let Some(frame) = poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx)).await else {
            break;
        };
        let Ok(data) = frame?.into_data() else {
            continue;
        };
        for item in decoder.push(data)? {
            if let Item::Event(event) = item {
                events.push(event.data);
            }
        }
    }
    Ok(events)
}

async fn read_to_end(response: Response<Body>) -> Result<Vec<String>, Error> {
    let (mut body, mut decoder, mut all) = (response.into_body(), Decoder::new(), Vec::new());
    loop {
        let events = next(&mut body, &mut decoder).await?;
        if events.is_empty() {
            return Ok(all);
        }
        all.extend(events);
    }
}

fn parsed(events: &[String]) -> Result<Vec<Value>, serde_json::Error> {
    events
        .iter()
        .map(|data| serde_json::from_str(data))
        .collect()
}

fn progress(step: u64) -> Value {
    json!({ "jsonrpc": "2.0", "method": "progress", "params": { "step": step } })
}

fn done() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "result": "done" })
}

async fn stopped(producing: &Producing) {
    let runtime = RuntimeHandle::current();
    while producing.0.load(Ordering::SeqCst) != 0 {
        runtime
            .sleep_until(runtime.now() + Duration::from_millis(5))
            .await;
    }
}

/// No configuration: a stream that ends by itself, its connection used again, and one ended by the client leaving.
async fn defaults() -> Result<(), Error> {
    let producing = Producing::default();
    let service = service(StreamConfig::default(), &producing);
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(move |request, cx| serve(Arc::clone(&service), request, cx))
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let url = format!("http://{}/rpc", server.local_addr());

    let events = read_to_end(call(&client, &url, "count").await?).await?;
    println!("count: {}", events.join(" "));
    assert_eq!(
        parsed(&events)?,
        [progress(1), progress(2), progress(3), done()]
    );
    assert_eq!(
        client.idle_connections(),
        1,
        "a finished stream leaves its connection"
    );

    let watch = call(&client, &url, "watch").await?;
    let mut body = watch.into_body();
    let first = parsed(&next(&mut body, &mut Decoder::new()).await?)?;
    assert_eq!(first[0], progress(1));
    drop(body);
    stopped(&producing).await;
    println!("watch: the client left, and the producer stopped");

    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}

/// A certificate for `localhost` made for this run, the server's configuration with it, and a client's that trusts it.
fn tls() -> Result<(Arc<rustls::ServerConfig>, Arc<rustls::ClientConfig>), Error> {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
    let certificate = made.cert.der().clone();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)?;
    let mut roots = RootCertStore::empty();
    roots.add(certificate)?;
    let client = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok((Arc::new(server), Arc::new(client)))
}

/// Overrides: TLS, one stream at a time, a shorter keep-alive, and a stream ended by the server shutting down.
async fn overrides() -> Result<(), Error> {
    let producing = Producing::default();
    let stream_config = StreamConfig {
        capacity: 4,
        keep_alive: Duration::from_secs(5),
        send_grace: Duration::from_secs(2),
        ..StreamConfig::default()
    };
    let service = service(stream_config, &producing);
    let (server_tls, client_tls) = tls()?;
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(TlsListener::new(listener, server_tls)?)
        .handler(move |request, cx| serve(Arc::clone(&service), request, cx))
        .config(Config {
            max_streams: Some(1),
            ..Config::default()
        })
        .build()?;
    let client = Client::builder()
        .connector(TlsConnector::new(Net::current()?, client_tls)?)
        .build()?;
    let url = format!("https://localhost:{}/rpc", server.local_addr().port());

    let watch = call(&client, &url, "watch").await?;
    assert_eq!(watch.status(), StatusCode::OK);
    let refused = call(&client, &url, "watch").await?;
    println!("a second stream is answered {}", refused.status());
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);

    let mut body = watch.into_body();
    let mut decoder = Decoder::new();
    let first = parsed(&next(&mut body, &mut decoder).await?)?;
    assert_eq!(first[0], progress(1));
    let reading = RuntimeHandle::current().spawn(async move {
        while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
            frame?;
        }
        Ok::<_, BodyError>(())
    });
    // A stream that watches for shutdown ends cleanly, well within the grace.
    server.shutdown(Duration::from_secs(5)).await;
    reading.await??;
    stopped(&producing).await;
    println!("watch: ended by the server shutting down");
    Ok(())
}

#[turul_rt::main]
async fn main() -> Result<(), Error> {
    // Bounds every wait above, so that a fault fails the run instead of hanging it.
    RuntimeHandle::current()
        .timeout(Duration::from_secs(60), async {
            defaults().await?;
            overrides().await
        })
        .await?
}
