//! JSON-RPC, by `turul-rpc`, served over HTTP and server-sent events, and a load driver that checks every answer.
//!
//! `POST /rpc` takes a request, a notification or a batch. `POST /rpc/stream` answers one request with a stream of
//! frames. `GET /stats` says how much work is in flight. The methods, their parameters, the batch size and the frames of
//! a stream are those of turul-rt's direct-dispatch workloads, so the difference between the two is the transport.
//! An expected answer is what the same dispatcher returns when it is called directly.

use std::future::{pending, poll_fn};
use std::hint::black_box;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_core::Stream;
use serde_json::{Value, json};
#[cfg(feature = "native")]
use turul_http::NativeConnector as Connector;
#[cfg(not(feature = "native"))]
use turul_http::TokioConnector as Connector;
use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::{
    Body, HttpClient, HttpError, Method, Request, RequestContext, Response, SendOptions, StatusCode,
};
use turul_rpc::r#async::ToJsonRpcError;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::error::JsonRpcErrorObject;
use turul_rpc::{
    JsonRpcDispatcher, JsonRpcFrame, JsonRpcHandler, JsonRpcMessage, RequestId, RequestParams,
    SessionContext, StreamingJsonRpcDispatcher, StreamingJsonRpcHandler,
};
use turul_rt::RuntimeHandle;
#[cfg(feature = "native")]
use turul_rt_native as backend;
#[cfg(not(feature = "native"))]
use turul_rt_tokio as backend;
use turul_sse::{Decoder, Event, EventStream, Item, StreamConfig};

#[cfg(feature = "native")]
pub const BACKEND: &str = "native";
#[cfg(not(feature = "native"))]
pub const BACKEND: &str = "tokio";

pub use backend::Runtime;

pub const BATCH: usize = 10;
pub const FRAMES: u32 = 16;
/// How long a client waits for the answer it is going to give up on.
const GIVE_UP: Duration = Duration::from_millis(5);
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
/// `disconnect` and `cancel` close a connection for every operation, so all their clients together start at most one in
/// this long: an unpaced run uses up the host's ephemeral ports within seconds.
const CLOSING_INTERVAL: Duration = Duration::from_micros(2_500);
const SHORT_ROUNDS: u64 = 2_000;
const LONG_ROUNDS: u64 = 200_000;
/// One `work` request in this many computes for `LONG_ROUNDS`.
const LONG_EVERY: u64 = 20;

const PARAMS: &str = r#"{"tenant":"acme","message":{"role":"user","messageId":"m-0001","parts":[{"kind":"text","text":"Summarise the quarterly report and list the three largest risks."}]},"configuration":{"acceptedOutputModes":["text/plain","application/json"],"historyLength":10}}"#;

#[derive(Debug, thiserror::Error)]
#[error("no method {0}")]
pub struct RpcError(String);

impl ToJsonRpcError for RpcError {
    fn to_error_object(&self) -> JsonRpcErrorObject {
        JsonRpcErrorObject::method_not_found(&self.0)
    }
}

/// Work in flight on the server: handlers that have started and not been dropped.
#[derive(Default)]
struct Live(AtomicUsize);

struct InFlight(Arc<Live>);

impl InFlight {
    fn new(live: &Arc<Live>) -> Self {
        live.0.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(live))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn compute(rounds: u64) -> u64 {
    (0..rounds).fold(0xcbf2_9ce4_8422_2325, |hash, index| {
        black_box((hash ^ (index & 0xff)).wrapping_mul(0x0100_0000_01b3))
    })
}

struct Methods;

#[async_trait]
impl JsonRpcHandler for Methods {
    type Error = RpcError;

    async fn handle(
        &self,
        method: &str,
        params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<Value, RpcError> {
        match method {
            "echo" => Ok(serde_json::to_value(params).expect("parameters serialise")),
            "work" => {
                let rounds = serde_json::to_value(params).expect("parameters serialise")["rounds"]
                    .as_u64()
                    .unwrap_or(0);
                Ok(json!(compute(rounds)))
            }
            "wait" => Ok(pending().await),
            other => Err(RpcError(other.to_owned())),
        }
    }

    async fn handle_notification(
        &self,
        _method: &str,
        params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<(), RpcError> {
        black_box(params);
        Ok(())
    }
}

/// The frames of one streamed request: progress, then the result, the task yielding before each. A stalled stream sends
/// its first frame and nothing more.
struct Frames {
    id: RequestId,
    sent: u32,
    yielded: bool,
    stalls: bool,
}

impl Stream for Frames {
    type Item = Result<JsonRpcFrame, RpcError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.stalls && self.sent == 1 {
            return Poll::Pending;
        }
        if self.sent == FRAMES {
            return Poll::Ready(None);
        }
        if !self.yielded {
            self.yielded = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.yielded = false;
        self.sent += 1;
        let request_id = self.id.clone();
        Poll::Ready(Some(Ok(if self.sent == FRAMES {
            JsonRpcFrame::FinalResult {
                request_id,
                result: json!({ "state": "completed" }),
            }
        } else {
            JsonRpcFrame::Progress {
                request_id,
                progress: json!(self.sent),
                progress_token: None,
            }
        })))
    }
}

struct Streamer;

#[async_trait]
impl StreamingJsonRpcHandler for Streamer {
    type Error = RpcError;

    async fn handle_streaming(
        &self,
        method: &str,
        _params: Option<RequestParams>,
        _session: Option<SessionContext>,
        id: RequestId,
    ) -> Pin<Box<dyn Stream<Item = Result<JsonRpcFrame, RpcError>> + Send>> {
        Box::pin(Frames {
            id,
            sent: 0,
            yielded: false,
            stalls: method == "stall",
        })
    }
}

struct Service {
    methods: JsonRpcDispatcher<RpcError>,
    streams: StreamingJsonRpcDispatcher<RpcError>,
    live: Arc<Live>,
}

fn dispatcher() -> JsonRpcDispatcher<RpcError> {
    let mut methods = JsonRpcDispatcher::new();
    methods.register_methods(
        ["echo", "work", "wait", "notify"]
            .map(str::to_owned)
            .to_vec(),
        Methods,
    );
    methods
}

fn with_type(body: Body, content_type: &'static str) -> Response<Body> {
    let mut response = Response::new(body);
    response
        .headers_mut()
        .insert("content-type", content_type.parse().expect("a value"));
    response
}

fn refused(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

async fn handle(
    service: Arc<Service>,
    request: Request<Body>,
    cx: RequestContext,
) -> Response<Body> {
    let path = request.uri().path().to_owned();
    if path == "/stats" {
        return Response::new(Body::from(
            service.live.0.load(Ordering::SeqCst).to_string(),
        ));
    }
    let in_flight = InFlight::new(&service.live);
    let Ok(body) = request.into_body().collect(1 << 20).await else {
        return refused(StatusCode::BAD_REQUEST);
    };
    let Ok(body) = std::str::from_utf8(&body) else {
        return refused(StatusCode::BAD_REQUEST);
    };
    match path.as_str() {
        "/rpc" => match service.methods.handle_batch(body).await {
            Some(reply) => with_type(Body::from(reply), "application/json"),
            None => refused(StatusCode::ACCEPTED),
        },
        "/rpc/stream" => {
            let Ok(JsonRpcMessage::Request(request)) = parse_json_rpc_message(body) else {
                return refused(StatusCode::BAD_REQUEST);
            };
            let mut frames = service
                .streams
                .handle_request_streaming(request, session())
                .await;
            let (events, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
            cx.spawn(async move {
                let _in_flight = in_flight;
                while let Some(frame) = poll_fn(|cx| frames.as_mut().poll_next(cx)).await {
                    let event = Event {
                        data: frame.to_json().to_string(),
                        ..Event::default()
                    };
                    if events.send(&event).await.is_err() {
                        return;
                    }
                }
            });
            with_type(body, "text/event-stream")
        }
        _ => refused(StatusCode::NOT_FOUND),
    }
}

fn session() -> SessionContext {
    SessionContext {
        session_id: String::new(),
        metadata: Default::default(),
        broadcaster: None,
        timestamp: 0,
        extensions: Default::default(),
    }
}

/// Serves on an ephemeral loopback port, with no connection cap.
pub async fn start(runtime: &RuntimeHandle) -> std::io::Result<Server> {
    let listener = backend::net::TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let mut streams = StreamingJsonRpcDispatcher::new();
    for method in ["stream", "stall"] {
        streams.register_streaming_method(method.to_owned(), Streamer);
    }
    let service = Arc::new(Service {
        methods: dispatcher(),
        streams,
        live: Arc::default(),
    });
    let handler =
        move |request: Request<Body>, cx: RequestContext| handle(Arc::clone(&service), request, cx);
    let config = Config {
        max_connections: None,
        ..Config::default()
    };
    Server::bind(listener, handler, config, runtime)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workload {
    /// One client, one request after another.
    Unary,
    Concurrent,
    Notify,
    /// Ten requests in one body.
    Batch,
    /// A stream of sixteen frames, read to its end.
    Stream,
    /// A stream left after its first frame.
    Disconnect,
    /// A request the client gives up on while its handler waits.
    Cancel,
    /// Requests that compute for a short time, one in twenty for a hundred times as long.
    Mixed,
}

impl Workload {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "unary" => Self::Unary,
            "concurrent" => Self::Concurrent,
            "notify" => Self::Notify,
            "batch" => Self::Batch,
            "stream" => Self::Stream,
            "disconnect" => Self::Disconnect,
            "cancel" => Self::Cancel,
            "mixed" => Self::Mixed,
            _ => return None,
        })
    }

    /// How many clients run when `active` are asked for.
    pub fn clients(self, active: usize) -> usize {
        if self == Self::Unary { 1 } else { active }
    }
}

fn request(method: &str, params: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":7,"method":"{method}","params":{params}}}"#)
}

/// A body to send and the answer it must get.
#[derive(Clone)]
struct Exchange {
    path: &'static str,
    body: String,
    status: StatusCode,
    reply: String,
}

async fn exchange(body: String) -> Exchange {
    let reply = dispatcher().handle_batch(&body).await;
    Exchange {
        path: "/rpc",
        body,
        status: if reply.is_some() {
            StatusCode::OK
        } else {
            StatusCode::ACCEPTED
        },
        reply: reply.unwrap_or_default(),
    }
}

/// What one client sends: the usual exchange and, for `mixed`, the long one.
struct Script {
    workload: Workload,
    usual: Exchange,
    long: Option<Exchange>,
}

async fn script(workload: Workload) -> Script {
    let streamed = |method| Exchange {
        path: "/rpc/stream",
        body: request(method, PARAMS),
        status: StatusCode::OK,
        reply: String::new(),
    };
    let work = |rounds: u64| exchange(request("work", &format!(r#"{{"rounds":{rounds}}}"#)));
    let usual = match workload {
        Workload::Unary | Workload::Concurrent => exchange(request("echo", PARAMS)).await,
        Workload::Notify => {
            exchange(format!(
                r#"{{"jsonrpc":"2.0","method":"notify","params":{PARAMS}}}"#
            ))
            .await
        }
        Workload::Batch => {
            exchange(format!(
                "[{}]",
                vec![request("echo", PARAMS); BATCH].join(",")
            ))
            .await
        }
        Workload::Stream => streamed("stream"),
        Workload::Disconnect => streamed("stall"),
        // Never answered, so there is no reply to expect.
        Workload::Cancel => Exchange {
            path: "/rpc",
            body: request("wait", PARAMS),
            status: StatusCode::OK,
            reply: String::new(),
        },
        Workload::Mixed => work(SHORT_ROUNDS).await,
    };
    let long = match workload {
        Workload::Mixed => Some(work(LONG_ROUNDS).await),
        _ => None,
    };
    Script {
        workload,
        usual,
        long,
    }
}

/// Why an operation was not the one asked for.
type Failure = String;

fn chain(error: &HttpError) -> Failure {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(next) = source {
        text = format!("{text} <- {next}");
        source = next.source();
    }
    text
}

/// Sends one exchange and checks what comes back. Returns the frames of a stream that were read.
async fn operate(
    runtime: &RuntimeHandle,
    client: &Client<Connector>,
    addr: SocketAddr,
    workload: Workload,
    exchange: &Exchange,
) -> Result<u32, Failure> {
    let message = Request::builder()
        .method(Method::POST)
        .uri(format!("http://{addr}{}", exchange.path))
        .header("content-type", "application/json")
        .body(Body::from(exchange.body.clone()))
        .expect("a request");
    let limit = if workload == Workload::Cancel {
        GIVE_UP
    } else {
        REQUEST_LIMIT
    };
    let options = SendOptions {
        deadline: Some(runtime.now() + limit),
        cancel: None,
    };
    let response = match client.send(message, options).await {
        Err(HttpError::Timeout) if workload == Workload::Cancel => return Ok(0),
        Err(error) => return Err(chain(&error)),
        Ok(_) if workload == Workload::Cancel => {
            return Err("a request that is never answered was answered".to_owned());
        }
        Ok(response) => response,
    };
    if response.status() != exchange.status {
        return Err(format!("status {}", response.status()));
    }
    runtime
        .timeout(
            REQUEST_LIMIT,
            read(workload, exchange, response.into_body()),
        )
        .await
        .map_err(|_| "the body did not finish".to_owned())?
}

async fn read(workload: Workload, exchange: &Exchange, mut body: Body) -> Result<u32, Failure> {
    if !matches!(workload, Workload::Stream | Workload::Disconnect) {
        let reply = body
            .collect(1 << 20)
            .await
            .map_err(|error| error.to_string())?;
        return if reply == exchange.reply.as_bytes() {
            Ok(0)
        } else {
            Err(format!(
                "{} bytes where {} were expected",
                reply.len(),
                exchange.reply.len()
            ))
        };
    }
    let mut decoder = Decoder::new();
    let (mut frames, mut last) = (0, String::new());
    while let Some(frame) = poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
    {
        let Ok(data) = frame.map_err(|error| error.to_string())?.into_data() else {
            continue;
        };
        for item in decoder.push(data).map_err(|error| error.to_string())? {
            let Item::Event(event) = item else { continue };
            frames += 1;
            last = event.data;
        }
        if workload == Workload::Disconnect && frames > 0 {
            return Ok(frames);
        }
    }
    if frames == FRAMES && last.contains("completed") {
        Ok(frames)
    } else {
        Err(format!("the stream ended after {frames} frames: {last}"))
    }
}

#[derive(Default)]
pub struct Report {
    /// Operations completed and checked after the warm-up.
    pub operations: u64,
    pub per_second: u64,
    pub frames_per_second: u64,
    /// Latency of those operations in microseconds, ascending.
    pub micros: Vec<u64>,
    /// Failures of the whole run, the warm-up included.
    pub failures: u64,
    pub first_failure: Option<String>,
    /// Handlers still in flight on the server a second after the load ended.
    pub live_after: Option<u64>,
}

struct Seen {
    micros: Vec<u64>,
    frames: u64,
    failures: u64,
    first_failure: Option<String>,
}

fn client(runtime: &RuntimeHandle) -> Client<Connector> {
    Client::new(Connector, runtime, ClientConfig::default())
}

async fn client_loop(
    runtime: RuntimeHandle,
    addr: SocketAddr,
    script: Arc<Script>,
    index: u64,
    active: u32,
    warm_up: Duration,
    run_for: Duration,
) -> Seen {
    let client = client(&runtime);
    let started = runtime.now();
    let mut seen = Seen {
        micros: Vec::new(),
        frames: 0,
        failures: 0,
        first_failure: None,
    };
    let mut turn = index;
    let pace = match script.workload {
        Workload::Disconnect | Workload::Cancel => CLOSING_INTERVAL * active,
        _ => Duration::ZERO,
    };
    while runtime.now() < started + run_for {
        turn += 1;
        let exchange = match &script.long {
            Some(long) if turn.is_multiple_of(LONG_EVERY) => long,
            _ => &script.usual,
        };
        let began = runtime.now();
        match operate(&runtime, &client, addr, script.workload, exchange).await {
            Ok(frames) if began >= started + warm_up => {
                seen.micros
                    .push(runtime.now().duration_since(began).as_micros() as u64);
                seen.frames += u64::from(frames);
            }
            Ok(_) => {}
            Err(failure) => {
                seen.failures += 1;
                seen.first_failure.get_or_insert(failure);
                runtime
                    .sleep_until(runtime.now() + Duration::from_millis(250))
                    .await;
            }
        }
        if !pace.is_zero() {
            runtime.sleep_until(began + pace).await;
        }
    }
    seen
}

async fn live_on(runtime: &RuntimeHandle, addr: SocketAddr) -> Option<u64> {
    let request = Request::builder()
        .uri(format!("http://{addr}/stats"))
        .body(Body::empty())
        .expect("a request");
    let options = SendOptions {
        deadline: Some(runtime.now() + REQUEST_LIMIT),
        cancel: None,
    };
    let response = client(runtime).send(request, options).await.ok()?;
    let body = response.into_body().collect(64).await.ok()?;
    std::str::from_utf8(&body).ok()?.parse().ok()
}

/// Runs `active` clients of `workload` against the server at `addr`, each on its own connection.
pub async fn drive(
    runtime: RuntimeHandle,
    addr: SocketAddr,
    workload: Workload,
    active: usize,
    warm_up: Duration,
    run_for: Duration,
) -> Report {
    let active = workload.clients(active);
    let script = Arc::new(script(workload).await);
    let clients: Vec<_> = (0..active as u64)
        .map(|index| {
            runtime.spawn(client_loop(
                runtime.clone(),
                addr,
                Arc::clone(&script),
                index,
                active as u32,
                warm_up,
                run_for,
            ))
        })
        .collect();
    let mut report = Report::default();
    let mut frames = 0;
    for client in clients {
        match client.await {
            Ok(seen) => {
                report.micros.extend(seen.micros);
                frames += seen.frames;
                report.failures += seen.failures;
                report.first_failure = report.first_failure.or(seen.first_failure);
            }
            Err(error) => {
                report.failures += 1;
                report.first_failure.get_or_insert(error.to_string());
            }
        }
    }
    report.micros.sort_unstable();
    report.operations = report.micros.len() as u64;
    let measured = run_for.saturating_sub(warm_up).as_secs_f64().max(0.001);
    report.per_second = (report.operations as f64 / measured) as u64;
    report.frames_per_second = (frames as f64 / measured) as u64;
    runtime
        .sleep_until(runtime.now() + Duration::from_secs(1))
        .await;
    report.live_after = live_on(&runtime, addr).await;
    report
}

/// The latency at `fraction` of the way through the ascending `sorted`, or zero if nothing was measured.
pub fn percentile(sorted: &[u64], fraction: f64) -> u64 {
    let index = (sorted.len().saturating_sub(1) as f64 * fraction).round() as usize;
    sorted.get(index).copied().unwrap_or(0)
}
