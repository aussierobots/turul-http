//! JSON-RPC, by `turul-rpc`, served over HTTP and server-sent events or dispatched in process, and a load driver that
//! checks every answer.
//!
//! `POST /rpc` takes a request, a notification or a batch. `POST /rpc/stream` answers one request with a stream of
//! frames, and `POST /rpc/ticks` with one whose frames come [`TICK`] apart, each stamped with when it was sent. `POST
//! /rpc/live` answers with a stream that stays open until the client leaves, a stamped event each [`LIVE_EVERY`], which
//! [`follow`] reads.
//! `GET /stats` says what the server's handlers have done and what the process has spent, and `GET /releases` when each
//! waiting handler was dropped. A load drives a server over a socket
//! ([`Target::Http`]) or calls the same dispatchers with no transport ([`Target::Direct`]), with the same bodies, request
//! ids, checks and number of operations in flight, so the difference between the two is the transport.
//!
//! A load is closed, each client sending its next operation when the last is answered, unless a rate is offered: then the
//! operations arrive on a fixed schedule whatever the server does, and each latency counts from its scheduled arrival.
//!
//! Every operation has request ids of its own. An answer must be, byte for byte, the one expected for those ids, and the
//! expected answers are checked against the JSON-RPC messages they have to be. A stamped event is compared as a message,
//! its stamp apart.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::future::{pending, poll_fn};
use std::hint::black_box;
use std::net::SocketAddr;
use std::pin::Pin;
#[cfg(feature = "tokio-block-in-place")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use async_trait::async_trait;
use futures_core::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use turul_http::hyper::{Client, Config, Server};
use turul_http::{
    Body, Bytes, HttpClient, HttpError, Method, Request, RequestContext, Response, SendOptions,
    StatusCode, TcpConnector,
};
use turul_rpc::r#async::ToJsonRpcError;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::error::JsonRpcErrorObject;
use turul_rpc::{
    JsonRpcDispatcher, JsonRpcFrame, JsonRpcHandler, JsonRpcMessage, RequestId, RequestParams,
    SessionContext, StreamingJsonRpcDispatcher, StreamingJsonRpcHandler,
};
use turul_rt::net::{Connect, Net};
use turul_rt::{Instant, JoinHandle, RuntimeHandle, TaskClass};
use turul_sse::{Decoder, Event, EventStream, Item, StreamConfig};

pub mod meter;

use meter::{Home, Listening, Meter, Usage, monotonic_ns};

pub const BATCH: usize = 10;
pub const FRAMES: u32 = 16;
/// How far apart the frames of a `ticks` stream are sent.
pub const TICK: Duration = Duration::from_millis(2);
/// How far apart the events of a `live` stream are sent.
pub const LIVE_EVERY: Duration = Duration::from_millis(500);
/// How long a client waits for the answer it is going to give up on. It covers connecting and sending, and a request
/// that has not reached its handler by then fails the run, so it is far longer than either takes on a busy machine.
const GIVE_UP: Duration = Duration::from_millis(100);
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
/// `disconnect` and `cancel` close a connection for every operation, so all their clients together start at most one in
/// this long: an unpaced run uses up the host's ephemeral ports within seconds.
const CLOSING_INTERVAL: Duration = Duration::from_micros(2_500);
const SHORT_ROUNDS: u64 = 2_000;
const LONG_ROUNDS: u64 = 200_000;
/// One `work` request in this many computes for `LONG_ROUNDS`.
const LONG_EVERY: u64 = 20;
/// Stands where the first request id goes when an exchange is made; the ids after it follow on.
const ID_MARK: i64 = 9_000_000_000_000;
/// Each client counts its ids from its own multiple of this.
const CLIENT_IDS: i64 = 1_000_000_000;
/// What the event encoder adds to data that is one line.
const EVENT_FRAMING: usize = "data: \n\n".len();

const PARAMS: &str = r#"{"tenant":"acme","message":{"role":"user","messageId":"m-0001","parts":[{"kind":"text","text":"Summarise the quarterly report and list the three largest risks."}]},"configuration":{"acceptedOutputModes":["text/plain","application/json"],"historyLength":10}}"#;

#[derive(Debug, thiserror::Error)]
#[error("no method {0}")]
pub struct RpcError(String);

impl ToJsonRpcError for RpcError {
    fn to_error_object(&self) -> JsonRpcErrorObject {
        JsonRpcErrorObject::method_not_found(&self.0)
    }
}

/// What a server's handlers have done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Requests and response streams being worked on.
    pub live: u64,
    /// Handlers that never answer: how many have been entered, and how many of those have been dropped.
    pub entered: u64,
    pub released: u64,
    /// Notifications handled.
    pub notified: u64,
}

#[derive(Default)]
struct Counters {
    live: AtomicU64,
    entered: AtomicU64,
    released: AtomicU64,
    /// The key of each waiting handler that was dropped, and when by [`monotonic_ns`].
    releases: Mutex<Vec<(i64, u64)>>,
    meter: Arc<Meter>,
}

impl Counters {
    fn read(&self) -> Stats {
        Stats {
            live: self.live.load(Ordering::SeqCst),
            entered: self.entered.load(Ordering::SeqCst),
            released: self.released.load(Ordering::SeqCst),
            notified: self.meter.notified.load(Ordering::SeqCst),
        }
    }
}

struct InFlight(Arc<Counters>);

impl InFlight {
    fn new(counters: &Arc<Counters>) -> Self {
        counters.live.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(counters))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
        self.0.meter.served.fetch_add(1, Ordering::SeqCst);
        tally();
    }
}

/// Requests served by each thread that has served one, on a cache line apart, so that counting costs no thread another's
/// line.
#[repr(align(128))]
struct Tally(AtomicU64);

static TALLIES: [Tally; 32] = [const { Tally(AtomicU64::new(0)) }; 32];

fn tally() {
    static THREADS: AtomicUsize = AtomicUsize::new(0);
    thread_local!(static SLOT: usize = THREADS.fetch_add(1, Ordering::Relaxed) % TALLIES.len());
    SLOT.with(|slot| TALLIES[*slot].0.fetch_add(1, Ordering::Relaxed));
}

/// How many requests each serving thread has served, the busiest first.
pub fn served_by_thread() -> Vec<u64> {
    let mut served: Vec<u64> = TALLIES
        .iter()
        .map(|tally| tally.0.load(Ordering::Relaxed))
        .filter(|served| *served > 0)
        .collect();
    served.sort_unstable_by(|a, b| b.cmp(a));
    served
}

/// Held by a handler that waits for what never comes, so it ends only by being dropped. `key` names the operation.
struct Waiting {
    counters: Arc<Counters>,
    key: i64,
}

impl Waiting {
    fn new(counters: &Arc<Counters>, key: i64) -> Self {
        counters.entered.fetch_add(1, Ordering::SeqCst);
        Self {
            counters: Arc::clone(counters),
            key,
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let at = monotonic_ns();
        self.counters
            .releases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((self.key, at));
        self.counters.released.fetch_add(1, Ordering::SeqCst);
    }
}

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

fn mix(hash: u64, rounds: std::ops::Range<u64>) -> u64 {
    rounds.fold(hash, |hash, index| {
        black_box((hash ^ (index & 0xff)).wrapping_mul(0x0100_0000_01b3))
    })
}

fn compute(rounds: u64) -> u64 {
    mix(SEED, 0..rounds)
}

/// [`compute`], giving the worker back after every `slice` rounds; never, when `slice` is zero.
async fn compute_in_slices(rounds: u64, slice: u64) -> u64 {
    let slice = if slice == 0 { rounds } else { slice };
    let (mut hash, mut done) = (SEED, 0);
    while done < rounds {
        let next = rounds.min(done.saturating_add(slice));
        hash = mix(hash, done..next);
        done = next;
        if done < rounds {
            yield_now().await;
        }
    }
    hash
}

async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

/// A task that stops when its awaiter is dropped, so work sent to other workers ends with its request.
struct Aborting<T>(JoinHandle<T>);

impl<T> Drop for Aborting<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs `work` where the handler is, or on the workers of `compute` when there are some.
async fn computed<F>(compute: Option<&RuntimeHandle>, work: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match compute {
        None => work.await,
        Some(handle) => {
            let mut task = Aborting(handle.spawn(work));
            (&mut task.0).await.expect("a computing task finishes")
        }
    }
}

struct Methods {
    counters: Arc<Counters>,
    /// Where known computation runs, when it is kept off the workers that serve.
    compute: Option<RuntimeHandle>,
}

#[async_trait]
impl JsonRpcHandler for Methods {
    type Error = RpcError;

    async fn handle(
        &self,
        method: &str,
        params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<Value, RpcError> {
        let result = match method {
            // `status` is the control probe's: the same answer, told apart by its method.
            "echo" | "status" => Ok(serde_json::to_value(params).expect("parameters serialise")),
            "work" => {
                let params = serde_json::to_value(params).expect("parameters serialise");
                let number = |name| params[name].as_u64().unwrap_or(0);
                let (rounds, slice) = (number("rounds"), number("slice"));
                if let Some(result) = self.in_place(rounds, slice) {
                    Ok(json!(result))
                } else {
                    let work = compute_in_slices(rounds, slice);
                    Ok(json!(computed(self.compute.as_ref(), work).await))
                }
            }
            "wait" => {
                let key = serde_json::to_value(params).expect("parameters serialise")["op"]
                    .as_i64()
                    .unwrap_or(0);
                let _waiting = Waiting::new(&self.counters, key);
                Ok(pending().await)
            }
            other => Err(RpcError(other.to_owned())),
        };
        let counted = match result {
            Ok(_) => &self.counters.meter.results,
            Err(_) => &self.counters.meter.refused,
        };
        counted.fetch_add(1, Ordering::Relaxed);
        result
    }

    async fn handle_notification(
        &self,
        _method: &str,
        params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<(), RpcError> {
        black_box(params);
        self.counters.meter.notified.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// How a stream's frames come to the task that asks for them. The frames are the same whichever it is.
enum Pace {
    /// The task wakes itself before each frame, as one that gives its worker back between them does.
    Yielding { yielded: bool },
    /// Every frame is there when it is asked for.
    Ready,
    /// Another task hands the frames over one at a time.
    Woken(Body),
}

impl Pace {
    /// A task that hands over one token for each frame, waiting for each to be taken before the next.
    fn woken() -> Self {
        let (sender, tokens) = Body::channel(1, 1);
        drop(RuntimeHandle::current().spawn(async move {
            for _ in 0..FRAMES {
                if sender.send(Bytes::from_static(b".")).await.is_err() {
                    return;
                }
            }
        }));
        Self::Woken(tokens)
    }
}

/// The frames of one streamed request: progress, then the result. A stalled stream sends its first frame and nothing
/// more.
struct Frames {
    id: RequestId,
    sent: u32,
    pace: Pace,
    stalled: Option<Waiting>,
    home: Home,
    meter: Arc<Meter>,
}

impl Stream for Frames {
    type Item = Result<JsonRpcFrame, RpcError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        this.home.visit(&this.meter.producer_moves);
        if this.stalled.is_some() && this.sent == 1 {
            return Poll::Pending;
        }
        if this.sent == FRAMES {
            return Poll::Ready(None);
        }
        match &mut this.pace {
            Pace::Yielding { yielded } => {
                *yielded = !*yielded;
                if *yielded {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
            }
            Pace::Ready => {}
            Pace::Woken(tokens) => {
                if !matches!(
                    ready!(http_body::Body::poll_frame(Pin::new(tokens), cx)),
                    Some(Ok(_))
                ) {
                    return Poll::Ready(None);
                }
            }
        }
        this.sent += 1;
        let request_id = this.id.clone();
        Poll::Ready(Some(Ok(if this.sent == FRAMES {
            JsonRpcFrame::FinalResult {
                request_id,
                result: json!({ "state": "completed" }),
            }
        } else {
            // A notification has no id: the request it reports on is named by its token.
            JsonRpcFrame::Notification {
                method: "progress".into(),
                params: Some(json!({ "progressToken": request_id, "progress": this.sent })),
            }
        })))
    }
}

struct Streamer(Arc<Counters>);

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
        let key = match &id {
            RequestId::Number(number) => *number,
            _ => 0,
        };
        Box::pin(Frames {
            id,
            sent: 0,
            pace: match method {
                "stream-ready" => Pace::Ready,
                "stream-woken" => Pace::woken(),
                _ => Pace::Yielding { yielded: false },
            },
            stalled: (method == "stall").then(|| Waiting::new(&self.0, key)),
            home: Home::default(),
            meter: Arc::clone(&self.0.meter),
        })
    }
}

/// Answers what no method is registered for, as an error, and counts it: a client cannot tell an unknown notification
/// from a handled one.
struct Unknown(Arc<Counters>);

#[async_trait]
impl JsonRpcHandler for Unknown {
    type Error = RpcError;

    async fn handle(
        &self,
        method: &str,
        _params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<Value, RpcError> {
        self.0.meter.refused.fetch_add(1, Ordering::Relaxed);
        Err(RpcError(method.to_owned()))
    }

    async fn handle_notification(
        &self,
        method: &str,
        params: Option<RequestParams>,
        session: Option<SessionContext>,
    ) -> Result<(), RpcError> {
        self.handle(method, params, session).await.map(drop)
    }
}

#[cfg(feature = "tokio-block-in-place")]
static BLOCK_IN_PLACE: AtomicBool = AtomicBool::new(false);

/// Has a call that computes without yielding run inside Tokio's `block_in_place`, in every server this process starts
/// after it. For the application-optimised Tokio arm, which is a setting of the whole process.
#[cfg(feature = "tokio-block-in-place")]
pub fn use_block_in_place() {
    BLOCK_IN_PLACE.store(true, Ordering::SeqCst);
}

impl Methods {
    /// `rounds` of computing done in place with the worker handed on: only when asked for, and only for work that
    /// would not yield and has no workers of its own to go to.
    #[cfg(feature = "tokio-block-in-place")]
    fn in_place(&self, rounds: u64, slice: u64) -> Option<u64> {
        let asked = BLOCK_IN_PLACE.load(Ordering::SeqCst);
        (asked && slice == 0 && self.compute.is_none()).then(|| {
            self.counters.meter.in_place.fetch_add(1, Ordering::SeqCst);
            turul_rt_tokio::block_in_place(|| compute(rounds))
        })
    }

    #[cfg(not(feature = "tokio-block-in-place"))]
    fn in_place(&self, _rounds: u64, _slice: u64) -> Option<u64> {
        None
    }
}

fn dispatcher(
    counters: &Arc<Counters>,
    compute: Option<RuntimeHandle>,
) -> JsonRpcDispatcher<RpcError> {
    let mut methods = JsonRpcDispatcher::new();
    methods.set_default_handler(Unknown(Arc::clone(counters)));
    methods.register_methods(
        ["echo", "work", "wait", "notify", "status"]
            .map(str::to_owned)
            .to_vec(),
        Methods {
            counters: Arc::clone(counters),
            compute,
        },
    );
    methods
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

/// The dispatchers behind a server, and behind a load that has none.
struct Service {
    methods: JsonRpcDispatcher<RpcError>,
    streams: StreamingJsonRpcDispatcher<RpcError>,
    counters: Arc<Counters>,
    /// The most bytes of a stream's frames a server joins into one write, when it joins them.
    coalesce: Option<usize>,
    /// Whether computing calls are spawned with the computing class, as `TURUL_RPC_TASK_CLASSES` asks.
    computing_class: bool,
    /// Whether control calls are spawned with the control class, as `TURUL_RPC_CONTROL_CLASS` asks.
    control_class: bool,
}

impl Service {
    /// The class to spawn the message's dispatch with, where one is asked for. Nothing is parsed when none is.
    fn class_of(&self, body: &str) -> Option<TaskClass> {
        if !self.computing_class && !self.control_class {
            return None;
        }
        class_by_method(body).filter(|class| match class {
            TaskClass::Control => self.control_class,
            _ => self.computing_class,
        })
    }

    fn new(coalesce: Option<usize>, compute: Option<RuntimeHandle>) -> Arc<Self> {
        let counters = Arc::<Counters>::default();
        let mut streams = StreamingJsonRpcDispatcher::new();
        for method in ["stream", "stream-ready", "stream-woken", "stall"] {
            streams.register_streaming_method(method.to_owned(), Streamer(Arc::clone(&counters)));
        }
        Arc::new(Self {
            methods: dispatcher(&counters, compute),
            streams,
            counters,
            coalesce,
            computing_class: std::env::var_os("TURUL_RPC_TASK_CLASSES").is_some(),
            control_class: std::env::var_os("TURUL_RPC_CONTROL_CLASS").is_some(),
        })
    }

    /// The answer to `GET /stats`: what the handlers have done, then what the process has spent.
    fn stats_line(&self) -> String {
        let Stats {
            live,
            entered,
            released,
            notified,
        } = self.counters.read();
        let usage = self.counters.meter.sample().line();
        format!("{live} {entered} {released} {notified} {usage}")
    }

    /// The frames that answer `body`, or `None` if it is not a request.
    async fn frames(&self, body: &str) -> Option<Pin<Box<dyn Stream<Item = JsonRpcFrame> + Send>>> {
        let Ok(JsonRpcMessage::Request(request)) = parse_json_rpc_message(body) else {
            return None;
        };
        Some(
            self.streams
                .handle_request_streaming(request, session())
                .await,
        )
    }
}

/// The dispatch and `/stats` of the measured server without its transport, for a control that serves the request and
/// response workloads some other way. Socket calls are not counted.
pub struct Control(Arc<Service>);

impl Default for Control {
    fn default() -> Self {
        Self(Service::new(None, None))
    }
}

impl Control {
    /// The status and body that answer `path`; a body answering `/rpc` is JSON.
    pub async fn answer(&self, path: &str, body: &[u8]) -> (u16, String) {
        match path {
            "/stats" => (200, self.0.stats_line()),
            "/rpc" => {
                let _in_flight = InFlight::new(&self.0.counters);
                let Ok(body) = std::str::from_utf8(body) else {
                    return (400, String::new());
                };
                match self.0.methods.handle_batch(body).await {
                    Some(reply) => (200, reply),
                    None => (202, String::new()),
                }
            }
            _ => (404, String::new()),
        }
    }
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
        return Response::new(Body::from(service.stats_line()));
    }
    if path == "/releases" {
        let releases = std::mem::take(
            &mut *service
                .counters
                .releases
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let mut lines = String::new();
        for (key, at) in releases {
            writeln!(lines, "{key} {at}").expect("a string takes it");
        }
        return Response::new(Body::from(lines));
    }
    let in_flight = InFlight::new(&service.counters);
    let Ok(body) = request.into_body().collect(1 << 20).await else {
        return refused(StatusCode::BAD_REQUEST);
    };
    let Ok(body) = std::str::from_utf8(&body) else {
        return refused(StatusCode::BAD_REQUEST);
    };
    match path.as_str() {
        // As a framework would: what it knows to compute is dispatched as such, in the request's scope.
        "/rpc" => match service.class_of(body) {
            Some(class) => {
                let (body, dispatching) = (body.to_owned(), Arc::clone(&service));
                let task = cx.task().class(class).spawn(async move {
                    let _in_flight = in_flight;
                    dispatching.methods.handle_batch(&body).await
                });
                match task.await {
                    Ok(Some(reply)) => with_type(Body::from(reply), "application/json"),
                    Ok(None) => refused(StatusCode::ACCEPTED),
                    Err(_) => refused(StatusCode::INTERNAL_SERVER_ERROR),
                }
            }
            None => match service.methods.handle_batch(body).await {
                Some(reply) => with_type(Body::from(reply), "application/json"),
                None => refused(StatusCode::ACCEPTED),
            },
        },
        "/rpc/stream" | "/rpc/ticks" => {
            let ticking = path == "/rpc/ticks";
            let Some(mut frames) = service.frames(body).await else {
                return refused(StatusCode::BAD_REQUEST);
            };
            let meter = Arc::clone(&service.counters.meter);
            meter.streams.fetch_add(1, Ordering::Relaxed);
            let (events, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
            cx.spawn(async move {
                let _in_flight = in_flight;
                // Each frame is due a `TICK` after the one before it was due, not after it was sent, so a timer's
                // rounding does not add up: a stream lasts as long on every backend.
                let mut due = None;
                while let Some(mut frame) = poll_fn(|cx| frames.as_mut().poll_next(cx)).await {
                    if ticking {
                        let runtime = RuntimeHandle::current();
                        due = Some(match due {
                            None => runtime.now(),
                            Some(before) => {
                                runtime.sleep_until(before + TICK).await;
                                before + TICK
                            }
                        });
                        stamp(&mut frame);
                    }
                    let event = Event {
                        data: frame.to_json().to_string(),
                        ..Event::default()
                    };
                    let finals = u64::from(matches!(frame, JsonRpcFrame::FinalResult { .. }));
                    if matches!(frame, JsonRpcFrame::Error { .. }) {
                        meter.refused.fetch_add(1, Ordering::Relaxed);
                    }
                    meter.frames.fetch_add(1, Ordering::Relaxed);
                    meter.finals.fetch_add(finals, Ordering::Relaxed);
                    if events.send(&event).await.is_err() {
                        meter.frames.fetch_sub(1, Ordering::Relaxed);
                        meter.finals.fetch_sub(finals, Ordering::Relaxed);
                        return;
                    }
                }
            });
            let body = match service.coalesce {
                Some(max_bytes) => body.coalesce(max_bytes),
                None => body,
            };
            with_type(body, "text/event-stream")
        }
        "/rpc/live" => {
            let meter = Arc::clone(&service.counters.meter);
            let (events, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
            cx.spawn(async move {
                let _in_flight = in_flight;
                let runtime = RuntimeHandle::current();
                let mut due = runtime.now();
                for seq in 0_u64.. {
                    due += LIVE_EVERY;
                    runtime.sleep_until(due).await;
                    let late = runtime.now().saturating_duration_since(due).as_micros() as u64;
                    let event = Event {
                        data: json!({ "seq": seq, "at": monotonic_ns(), "late": late }).to_string(),
                        ..Event::default()
                    };
                    meter.live_events.fetch_add(1, Ordering::Relaxed);
                    if events.send(&event).await.is_err() {
                        meter.live_events.fetch_sub(1, Ordering::Relaxed);
                        return;
                    }
                }
            });
            with_type(body, "text/event-stream")
        }
        _ => refused(StatusCode::NOT_FOUND),
    }
}

/// The class of task a framework would give the message, by the method it names, where it is not the ordinary one.
/// Only the name is read, borrowed from the body: the rest is skipped, as by a framework that parses it once later.
fn class_by_method(body: &str) -> Option<TaskClass> {
    #[derive(Deserialize)]
    struct Named<'a> {
        #[serde(borrow)]
        method: Cow<'a, str>,
    }
    // A derived struct would also be read from an array, by position.
    if !body.trim_start().starts_with('{') {
        return None;
    }
    match serde_json::from_str::<Named>(body).ok()?.method.as_ref() {
        "work" => Some(TaskClass::Cpu),
        "status" => Some(TaskClass::Control),
        _ => None,
    }
}

/// Puts the time of sending in a frame: beside the progress, or in the result.
fn stamp(frame: &mut JsonRpcFrame) {
    let at = monotonic_ns();
    match frame {
        JsonRpcFrame::Notification {
            params: Some(params),
            ..
        } => params["at"] = json!(at),
        JsonRpcFrame::FinalResult { result, .. } => result["at"] = json!(at),
        _ => {}
    }
}

/// Serves on an ephemeral loopback port, with no connection cap, and gives the meter the server counts in. With
/// `coalesce`, a stream's frames are joined into writes of about that many bytes while they keep arriving.
///
/// With `count_sockets` every connection counts its socket calls, which costs atomic operations a plain server does not
/// make: a comparison of performance leaves it off.
pub async fn start(
    net: &Net,
    coalesce: Option<usize>,
    count_sockets: bool,
    timeouts: bool,
    compute: Option<RuntimeHandle>,
) -> std::io::Result<(Server, Arc<Meter>)> {
    // Loopback unless a study runs the load on another machine.
    let ip = std::env::var("TURUL_RPC_BIND")
        .ok()
        .and_then(|ip| ip.parse().ok())
        .unwrap_or(std::net::IpAddr::from([127, 0, 0, 1]));
    let listener = net.bind((ip, 0).into()).await?;
    let service = Service::new(coalesce, compute);
    let meter = Arc::clone(&service.counters.meter);
    let listener = Listening {
        inner: listener,
        meter: count_sockets.then(|| Arc::clone(&meter)),
    };
    let handler =
        move |request: Request<Body>, cx: RequestContext| handle(Arc::clone(&service), request, cx);
    let mut config = Config {
        max_connections: None,
        ..Config::default()
    };
    if !timeouts {
        config.request_timeout = None;
        config.header_read_timeout = None;
        config.write_timeout = None;
    }
    Ok((
        Server::builder()
            .listener(listener)
            .handler(handler)
            .config(config)
            .build()?,
        meter,
    ))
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
    /// A stream of sixteen stamped frames sent [`TICK`] apart, for the time a frame takes to arrive.
    Ticks,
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
            "ticks" => Self::Ticks,
            _ => return None,
        })
    }

    /// How many clients run when `active` are asked for.
    pub fn clients(self, active: usize) -> usize {
        if self == Self::Unary { 1 } else { active }
    }

    /// Whether the operations take a set time or are held to a rate, so that their number in a second says nothing about
    /// capacity. These workloads need a transport.
    pub fn paced(self) -> bool {
        self.closes() || self == Self::Ticks
    }

    /// Whether every operation ends by the client leaving, which closes its connection.
    pub fn closes(self) -> bool {
        matches!(self, Self::Disconnect | Self::Cancel)
    }
}

/// A body or an answer with its request ids left out.
struct Template(Vec<String>);

impl Template {
    /// Splits `text` where `ids` ids stand, which are [`ID_MARK`] and the numbers after it, in that order.
    fn new(text: &str, ids: usize) -> Self {
        let mut parts = Vec::with_capacity(ids + 1);
        let mut rest = text;
        for id in (ID_MARK..).take(ids) {
            let (before, after) = rest
                .split_once(&id.to_string())
                .expect("every id, in order");
            parts.push(before.to_owned());
            rest = after;
        }
        parts.push(rest.to_owned());
        Self(parts)
    }

    /// The text with `first` and the numbers after it for its ids.
    fn render(&self, first: i64) -> String {
        let mut text = self.0[0].clone();
        for (id, part) in (first..).zip(&self.0[1..]) {
            write!(text, "{id}{part}").expect("a string takes it");
        }
        text
    }
}

/// What a stream's events are checked against.
enum Events {
    /// The data of each event, byte for byte.
    Exact(Vec<Template>),
    /// The message of each event, once the time it was sent is taken out of it.
    Stamped,
}

impl Events {
    fn len(&self) -> usize {
        match self {
            Self::Exact(frames) => frames.len(),
            Self::Stamped => FRAMES as usize,
        }
    }
}

enum Answer {
    /// The whole body of the reply, which is empty for a notification.
    Reply(Template),
    /// The message the reply must be, however its members are ordered.
    Message(Value),
    Stream(Events),
    /// None comes, and the client gives up.
    Never,
}

/// A body to send and what must come back.
struct Exchange {
    path: &'static str,
    body: Template,
    status: StatusCode,
    content_type: Option<&'static str>,
    answer: Answer,
}

fn request(id: i64, method: &str, params: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#)
}

/// The message that answers request `id` with `result`.
fn answered(id: i64, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The message that is frame `number` of the stream answering request `id`.
fn frame(id: i64, number: u32) -> Value {
    if number == FRAMES {
        answered(id, json!({ "state": "completed" }))
    } else {
        let params = json!({ "progressToken": id, "progress": number });
        json!({ "jsonrpc": "2.0", "method": "progress", "params": params })
    }
}

/// An exchange over `/rpc`. What the dispatcher answers `body` with must be `expected`.
async fn exchange(body: String, ids: usize, expected: Option<Value>) -> Exchange {
    let reply = dispatcher(&Arc::default(), None).handle_batch(&body).await;
    let message = reply
        .as_deref()
        .map(|reply| serde_json::from_str::<Value>(reply).expect("a reply is JSON"));
    assert_eq!(message, expected, "the dispatcher's answer to {body}");
    Exchange {
        path: "/rpc",
        body: Template::new(&body, ids),
        status: if reply.is_some() {
            StatusCode::OK
        } else {
            StatusCode::ACCEPTED
        },
        content_type: reply.as_ref().map(|_| "application/json"),
        answer: Answer::Reply(Template::new(&reply.unwrap_or_default(), ids)),
    }
}

/// What one client sends: the usual exchange and, for `mixed`, the long one.
struct Script {
    workload: Workload,
    usual: Exchange,
    long: Option<Exchange>,
}

async fn script(workload: Workload) -> Script {
    let params: Value = serde_json::from_str(PARAMS).expect("the parameters are JSON");
    let echo = || request(ID_MARK, "echo", PARAMS);
    let work = |rounds: u64| {
        exchange(
            request(ID_MARK, "work", &format!(r#"{{"rounds":{rounds}}}"#)),
            1,
            Some(answered(ID_MARK, json!(compute(rounds)))),
        )
    };
    let streamed = |method| Exchange {
        path: "/rpc/stream",
        body: Template::new(&request(ID_MARK, method, PARAMS), 1),
        status: StatusCode::OK,
        content_type: Some("text/event-stream"),
        answer: Answer::Stream(Events::Exact(
            (1..=FRAMES)
                .map(|number| Template::new(&frame(ID_MARK, number).to_string(), 1))
                .collect(),
        )),
    };
    let usual = match workload {
        Workload::Unary | Workload::Concurrent => {
            exchange(echo(), 1, Some(answered(ID_MARK, params))).await
        }
        Workload::Notify => {
            let body = format!(r#"{{"jsonrpc":"2.0","method":"notify","params":{PARAMS}}}"#);
            exchange(body, 0, None).await
        }
        Workload::Batch => {
            let ids = || (ID_MARK..).take(BATCH);
            let bodies: Vec<_> = ids().map(|id| request(id, "echo", PARAMS)).collect();
            let replies = ids().map(|id| answered(id, params.clone())).collect();
            exchange(
                format!("[{}]", bodies.join(",")),
                BATCH,
                Some(Value::Array(replies)),
            )
            .await
        }
        Workload::Stream => streamed("stream"),
        Workload::Disconnect => streamed("stall"),
        Workload::Ticks => Exchange {
            path: "/rpc/ticks",
            answer: Answer::Stream(Events::Stamped),
            ..streamed("stream")
        },
        Workload::Cancel => Exchange {
            path: "/rpc",
            // The handler has no request id, so the parameters name the operation.
            body: Template::new(
                &request(
                    ID_MARK,
                    "wait",
                    &format!(r#"{{"op":{},"context":{PARAMS}}}"#, ID_MARK + 1),
                ),
                2,
            ),
            status: StatusCode::OK,
            content_type: None,
            answer: Answer::Never,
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

/// What one operation showed besides being right.
#[derive(Default)]
struct Observed {
    /// The frames of a stream that were read.
    frames: u32,
    /// The bytes of the reply's body.
    bytes: usize,
    /// When each event of a stream arrived.
    arrivals: Vec<Instant>,
    /// How long each stamped event was on its way, in microseconds.
    deliveries: Vec<u64>,
    /// When the client left, by [`monotonic_ns`], and the key its waiting handler is released under.
    gave_up: Option<(i64, u64)>,
}

/// Sends one exchange with request ids from `id` and checks what comes back.
async fn operate(
    runtime: &RuntimeHandle,
    client: &Client<TcpConnector<Net>>,
    addr: SocketAddr,
    workload: Workload,
    exchange: &Exchange,
    id: i64,
    observed: &mut Observed,
) -> Result<(), Failure> {
    let message = Request::builder()
        .method(Method::POST)
        .uri(format!("http://{addr}{}", exchange.path))
        .header("content-type", "application/json")
        .body(Body::from(exchange.body.render(id)))
        .expect("a request");
    let never = matches!(exchange.answer, Answer::Never);
    let options = SendOptions {
        deadline: Some(runtime.now() + if never { GIVE_UP } else { REQUEST_LIMIT }),
        cancel: None,
    };
    let response = match client.send(message, options).await {
        Err(HttpError::Timeout) if never => {
            observed.gave_up = Some((id + 1, monotonic_ns()));
            return Ok(());
        }
        Err(error) => return Err(chain(&error)),
        Ok(_) if never => return Err("a request that is never answered was answered".to_owned()),
        Ok(response) => response,
    };
    if response.status() != exchange.status {
        return Err(format!("status {}", response.status()));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok());
    if content_type != exchange.content_type {
        return Err(format!("content type {content_type:?}"));
    }
    let body = response.into_body();
    let read = async {
        match &exchange.answer {
            Answer::Reply(reply) => {
                let bytes = body
                    .collect(1 << 20)
                    .await
                    .map_err(|error| error.to_string())?;
                observed.bytes = bytes.len();
                replied(&bytes, reply, id)
            }
            Answer::Message(expected) => {
                let bytes = body
                    .collect(1 << 20)
                    .await
                    .map_err(|error| error.to_string())?;
                observed.bytes = bytes.len();
                match serde_json::from_slice::<Value>(&bytes) {
                    Ok(got) if got == *expected => Ok(()),
                    _ => Err(format!(
                        "the reply to {id} was {} where {expected} was expected",
                        String::from_utf8_lossy(&bytes)
                    )),
                }
            }
            Answer::Stream(events) => {
                let leave = workload == Workload::Disconnect;
                read_events(runtime, events, id, body, leave, observed).await?;
                // The body is dropped by now, which is the client leaving.
                if leave {
                    observed.gave_up = Some((id, monotonic_ns()));
                }
                Ok(())
            }
            Answer::Never => Err("no answer was expected".to_owned()),
        }
    };
    runtime
        .timeout(REQUEST_LIMIT, read)
        .await
        .map_err(|_| "the body did not finish".to_owned())?
}

/// Checks a whole reply against the one expected for `id`.
fn replied(got: &[u8], expected: &Template, id: i64) -> Result<(), Failure> {
    let expected = expected.render(id);
    if got == expected.as_bytes() {
        Ok(())
    } else {
        Err(format!(
            "the reply to {id} was {} where {expected} was expected",
            String::from_utf8_lossy(got)
        ))
    }
}

/// Takes the time of sending out of a stamped message.
fn unstamp(mut message: Value) -> Option<(u64, Value)> {
    let stamped = if message.get("result").is_some() {
        "result"
    } else {
        "params"
    };
    let at = message
        .get_mut(stamped)?
        .as_object_mut()?
        .remove("at")?
        .as_u64()?;
    Some((at, message))
}

/// Reads an event stream: each event must be the next frame of the answer to `id`, and nothing else may be on the wire.
/// With `leave`, stops after the first.
async fn read_events(
    runtime: &RuntimeHandle,
    events: &Events,
    id: i64,
    mut body: Body,
    leave: bool,
    observed: &mut Observed,
) -> Result<(), Failure> {
    let mut decoder = Decoder::new();
    let (mut read, mut received, mut expected_bytes) = (0, 0, 0);
    while let Some(frame) = poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
    {
        let Ok(data) = frame.map_err(|error| error.to_string())?.into_data() else {
            continue;
        };
        received += data.len();
        for item in decoder.push(data).map_err(|error| error.to_string())? {
            if read == events.len() {
                return Err(format!("after the last frame came {item:?}"));
            }
            observed.arrivals.push(runtime.now());
            let Item::Event(event) = item else {
                return Err(format!(
                    "frame {} of the answer to {id} was {item:?}",
                    read + 1
                ));
            };
            let (data, right) = match events {
                Events::Exact(frames) => {
                    let data = frames[read].render(id);
                    let right = event.data == data;
                    (data, right)
                }
                Events::Stamped => {
                    let sent = serde_json::from_str(&event.data).ok().and_then(unstamp);
                    let right = sent.is_some_and(|(at, message)| {
                        observed
                            .deliveries
                            .push(monotonic_ns().saturating_sub(at) / 1_000);
                        message == frame_of(id, read)
                    });
                    (event.data.clone(), right)
                }
            };
            expected_bytes += data.len() + EVENT_FRAMING;
            read += 1;
            let expected = Event {
                data,
                ..Event::default()
            };
            if !right || event != expected {
                return Err(format!("frame {read} of the answer to {id} was {event:?}"));
            }
        }
        if leave && read > 0 {
            break;
        }
    }
    let wanted = if leave { 1 } else { events.len() };
    if read != wanted {
        Err(format!(
            "{read} frames were read where {wanted} were expected"
        ))
    } else if received != expected_bytes {
        Err(format!(
            "{received} bytes came where the frames take {expected_bytes}"
        ))
    } else {
        observed.frames = read as u32;
        observed.bytes = received;
        Ok(())
    }
}

/// The message of the frame that follows `before` others.
fn frame_of(id: i64, before: usize) -> Value {
    frame(id, before as u32 + 1)
}

/// Lets the runtime run other work once, as a connection's task has before its request arrives.
async fn reschedule() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

/// Dispatches one exchange with no transport and checks what comes back.
async fn dispatch(
    service: &Service,
    exchange: &Exchange,
    id: i64,
    observed: &mut Observed,
) -> Result<(), Failure> {
    reschedule().await;
    let body = exchange.body.render(id);
    match &exchange.answer {
        Answer::Reply(reply) => {
            let got = service
                .methods
                .handle_batch(&body)
                .await
                .unwrap_or_default();
            replied(got.as_bytes(), reply, id)
        }
        Answer::Stream(Events::Exact(frames)) => {
            let mut stream = service.frames(&body).await.ok_or("not a request")?;
            let mut read = 0;
            while let Some(frame) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
                let data = frame.to_json().to_string();
                if frames.get(read).is_none_or(|next| next.render(id) != data) {
                    return Err(format!(
                        "frame {} of the answer to {id} was {data}",
                        read + 1
                    ));
                }
                read += 1;
            }
            if read == frames.len() {
                observed.frames = read as u32;
                Ok(())
            } else {
                Err(format!("the stream ended after {read} frames"))
            }
        }
        Answer::Message(_) | Answer::Stream(Events::Stamped) | Answer::Never => {
            Err("this exchange needs a transport".to_owned())
        }
    }
}

/// What a checked reply was.
#[derive(Debug)]
pub struct Checked {
    /// The bytes of its body.
    pub bytes: usize,
    /// The events of a stream; none for a whole reply.
    pub events: u32,
}

/// The one correct answer to `body` posted to `path`, for the requests the loads of the `agent` study make, and the
/// request's id. On the streaming path that is the sixteen frames, whatever method the body names.
fn offered(path: &str, body: &str) -> Result<(Exchange, i64), Failure> {
    let message: Value = serde_json::from_str(body).map_err(|error| error.to_string())?;
    let id = match message.get("id") {
        Some(id) => Some(id.as_i64().ok_or("an id that is not a number")?),
        None => None,
    };
    let (path, status, content_type, answer) = match (path, id) {
        ("/rpc/stream", Some(id)) => (
            "/rpc/stream",
            StatusCode::OK,
            Some("text/event-stream"),
            Answer::Stream(Events::Exact(
                (1..=FRAMES)
                    .map(|number| Template::new(&frame(id, number).to_string(), 0))
                    .collect(),
            )),
        ),
        ("/rpc", Some(id)) => {
            let result = match message["method"].as_str() {
                Some("work") => json!(compute(message["params"]["rounds"].as_u64().unwrap_or(0))),
                _ => message["params"].clone(),
            };
            let reply = Answer::Message(answered(id, result));
            ("/rpc", StatusCode::OK, Some("application/json"), reply)
        }
        ("/rpc", None) => (
            "/rpc",
            StatusCode::ACCEPTED,
            None,
            Answer::Reply(Template::new("", 0)),
        ),
        _ => return Err(format!("no load posts {body} to {path}")),
    };
    let exchange = Exchange {
        path,
        body: Template::new(body, 0),
        status,
        content_type,
        answer,
    };
    Ok((exchange, id.unwrap_or_default()))
}

/// Posts `body` to `path` once and holds the reply to the one correct answer.
pub async fn check(net: &Net, addr: SocketAddr, path: &str, body: &str) -> Result<Checked, String> {
    ask(&client(net), addr, &offered(path, body)?).await
}

async fn ask(
    client: &Client<TcpConnector<Net>>,
    addr: SocketAddr,
    (exchange, id): &(Exchange, i64),
) -> Result<Checked, String> {
    let mut observed = Observed::default();
    let runtime = RuntimeHandle::current();
    operate(
        &runtime,
        client,
        addr,
        Workload::Unary,
        exchange,
        *id,
        &mut observed,
    )
    .await?;
    Ok(Checked {
        bytes: observed.bytes,
        events: observed.frames,
    })
}

/// How often [`probe`] asks.
const PROBE_EVERY: Duration = Duration::from_millis(50);

/// What [`probe`] saw: the replies that passed, by the kind of request, and those that did not.
#[derive(Debug, Default)]
pub struct Probed {
    pub unary: u64,
    pub notifications: u64,
    pub streams: u64,
    pub failures: u64,
    pub first_failure: Option<String>,
}

/// Checks the replies to `loads`, each a path and a body, one request every [`PROBE_EVERY`] in turn for `run_for`: what
/// a server answers under load, beside whatever offers it.
pub async fn probe(
    net: &Net,
    addr: SocketAddr,
    loads: &[(String, String)],
    run_for: Duration,
) -> Result<Probed, String> {
    let offered: Vec<_> = loads
        .iter()
        .map(|(path, body)| offered(path, body))
        .collect::<Result<_, _>>()?;
    if offered.is_empty() {
        return Err("nothing to probe".to_owned());
    }
    let (runtime, client) = (RuntimeHandle::current(), client(net));
    let (mut due, end) = (runtime.now(), runtime.now() + run_for);
    let mut seen = Probed::default();
    for load in offered.iter().cycle() {
        if due >= end || runtime.now() >= end {
            break;
        }
        runtime.sleep_until(due).await;
        due += PROBE_EVERY;
        seen.tally(load.0.status, ask(&client, addr, load).await);
    }
    Ok(seen)
}

impl Probed {
    /// Counts the answer to a request of `status`.
    fn tally(&mut self, status: StatusCode, answer: Result<Checked, String>) {
        match answer {
            Ok(checked) if checked.events > 0 => self.streams += 1,
            Ok(_) if status == StatusCode::ACCEPTED => self.notifications += 1,
            Ok(_) => self.unary += 1,
            Err(failure) => {
                self.failures += 1;
                self.first_failure.get_or_insert(failure);
            }
        }
    }
}

/// `body` asked under the id `number`; a notification as it is.
fn numbered(body: &str, number: u64) -> Result<String, Failure> {
    let mut message: Value = serde_json::from_str(body).map_err(|error| error.to_string())?;
    if let Some(id) = message.get_mut("id") {
        *id = json!(number);
    }
    Ok(message.to_string())
}

/// Asks each of `loads` `count` times over `clients` connections of its own, all the loads at once and every request
/// under an id no other has, and holds every reply to the one correct answer.
pub async fn strict(
    net: &Net,
    addr: SocketAddr,
    loads: &[(String, String)],
    count: u64,
    clients: usize,
) -> Result<Probed, String> {
    if loads.is_empty() || count == 0 || clients == 0 {
        return Err("nothing to ask".to_owned());
    }
    // A load that nothing answers is refused before any is asked.
    for (path, body) in loads {
        offered(path, body)?;
    }
    let runtime = RuntimeHandle::current();
    let tasks: Vec<_> = (0u64..)
        .zip(loads)
        .flat_map(|(at, load)| (0..clients as u64).map(move |first| (at * count, load, first)))
        .map(|(base, (path, body), first)| {
            let (net, path, body) = (net.clone(), path.clone(), body.clone());
            runtime.spawn(async move {
                let client = client(&net);
                let mut seen = Probed::default();
                for number in (first..count).step_by(clients) {
                    let asked =
                        numbered(&body, base + number + 1).and_then(|body| offered(&path, &body));
                    match asked {
                        Ok(load) => seen.tally(load.0.status, ask(&client, addr, &load).await),
                        Err(failure) => seen.tally(StatusCode::OK, Err(failure)),
                    }
                }
                seen
            })
        })
        .collect();
    let mut all = Probed::default();
    for task in tasks {
        let seen = task.await.map_err(|error| error.to_string())?;
        all.unary += seen.unary;
        all.notifications += seen.notifications;
        all.streams += seen.streams;
        all.failures += seen.failures;
        all.first_failure = all.first_failure.or(seen.first_failure);
    }
    Ok(all)
}

/// What a load drives.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// A server made by [`start`], over a socket.
    Http(SocketAddr),
    /// The dispatchers themselves, in the load's own process.
    Direct,
}

#[derive(Clone)]
enum Way {
    Http(SocketAddr),
    Direct(Arc<Service>),
}

#[derive(Default)]
pub struct Report {
    /// Operations completed and checked after the warm-up.
    pub operations: u64,
    pub per_second: u64,
    pub frames_per_second: u64,
    /// Latency of those operations in microseconds, ascending, from each one's arrival: with an offered rate that
    /// includes the time the load generator took to send it.
    pub micros: Vec<u64>,
    /// The same operations timed from when each was sent.
    pub service_micros: Vec<u64>,
    /// What was measured, each with when, so that a study can cut every stream of a load to one window.
    pub samples: Vec<Sample>,
    /// Operations completed and checked in the whole run, the warm-up included.
    pub passed: u64,
    /// Failures of the whole run, the warm-up included.
    pub failures: u64,
    /// The failures by kind.
    pub classes: BTreeMap<&'static str, u64>,
    pub first_failure: Option<String>,
    /// What the handlers did during the load and, for `live`, what was still being worked on a second after it. `None`
    /// if the server could not say.
    pub server: Option<Stats>,
    /// What the serving process did and spent between the end of the warm-up and the end of the load's schedule, its
    /// `at_us` the length of that window. `None` if the server could not say. Dispatched directly, the load's own work
    /// is in it.
    pub usage: Option<Usage>,
    /// For a stream, the time from the start of an operation to its first event, in microseconds, ascending.
    pub first_micros: Vec<u64>,
    /// The times between one event of a stream and the next as the client read them.
    pub gap_micros: Vec<u64>,
    /// The times stamped events took to arrive.
    pub delivery_micros: Vec<u64>,
    /// The times from a client leaving to the drop of the handler that was waiting for it.
    pub release_micros: Vec<u64>,
    /// Operations a client left whose handler the server did not report as dropped.
    pub unreleased: u64,
    /// Operations a client left, in the unmeasured first second, before their request reached a handler.
    pub unstarted: u64,
}

impl Report {
    /// Why this run of `workload` does not count, if it does not: a failed operation, nothing measured, a server that
    /// cannot say what it did, or work that never reached its handler or was never let go.
    pub fn verify(&self, workload: Workload) -> Result<(), String> {
        if self.failures > 0 {
            return Err(format!(
                "{} operations failed, the first: {}",
                self.failures,
                self.first_failure.as_deref().unwrap_or("no reason kept")
            ));
        }
        if self.operations == 0 {
            return Err("nothing was measured".to_owned());
        }
        if self.usage.is_none_or(|usage| usage.served == 0) {
            return Err("what the measured window cost is unknown".to_owned());
        }
        if self.unreleased > 0 {
            return Err(format!(
                "{} clients left and no release of their handlers was reported; the server says {:?} for {} operations",
                self.unreleased, self.server, self.passed
            ));
        }
        let server = self.server.ok_or("what the server did is unknown")?;
        if server.live != 0 {
            return Err(format!("{} handlers are still in flight", server.live));
        }
        if server.entered != server.released {
            return Err(format!(
                "{} waiting handlers were entered and {} released",
                server.entered, server.released
            ));
        }
        let handled = match workload {
            Workload::Disconnect | Workload::Cancel => server.entered,
            Workload::Notify => server.notified,
            _ => return Ok(()),
        };
        if handled + self.unstarted != self.passed {
            return Err(format!(
                "handlers ran {handled} times for {} operations, {} left before reaching one",
                self.passed, self.unstarted
            ));
        }
        Ok(())
    }
}

/// One measurement of a load.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// `op`, an operation's latency; `delivery`, one event's time on its way; `release`, from a client leaving to the
    /// server letting go.
    pub kind: &'static str,
    /// When the operation began, or the client left, by [`monotonic_ns`].
    pub at_ns: u64,
    pub micros: u64,
}

#[derive(Default)]
struct Seen {
    samples: Vec<Sample>,
    micros: Vec<u64>,
    service_micros: Vec<u64>,
    frames: u64,
    passed: u64,
    failures: u64,
    /// The failures by kind.
    classes: BTreeMap<&'static str, u64>,
    first_failure: Option<String>,
    first_micros: Vec<u64>,
    gap_micros: Vec<u64>,
    delivery_micros: Vec<u64>,
    /// The operations this client left: the key, when, and whether after the warm-up.
    gave_up: Vec<(i64, u64, bool)>,
}

impl Seen {
    fn fail(&mut self, failure: Failure) {
        self.failures += 1;
        *self.classes.entry(class_of(&failure)).or_default() += 1;
        self.first_failure.get_or_insert(failure);
    }

    /// Takes what a passed operation that began at `began` showed.
    fn take(
        &mut self,
        observed: &Observed,
        began: Instant,
        sent: Instant,
        now: Instant,
        measured: bool,
    ) {
        self.passed += 1;
        if let Some((key, at)) = observed.gave_up {
            self.gave_up.push((key, at, measured));
        }
        if !measured {
            return;
        }
        let micros = |from: Instant, to: Instant| to.saturating_duration_since(from).as_micros();
        let ago = now.saturating_duration_since(began).as_nanos() as u64;
        let at_ns = monotonic_ns().saturating_sub(ago);
        let sample = |kind, micros| Sample {
            kind,
            at_ns,
            micros,
        };
        self.samples.push(sample("op", micros(began, now) as u64));
        self.samples.extend(
            observed
                .deliveries
                .iter()
                .map(|delivery| sample("delivery", *delivery)),
        );
        self.micros.push(micros(began, now) as u64);
        self.service_micros.push(micros(sent, now) as u64);
        self.frames += u64::from(observed.frames);
        if let Some(first) = observed.arrivals.first() {
            self.first_micros.push(micros(began, *first) as u64);
        }
        self.gap_micros.extend(
            observed
                .arrivals
                .windows(2)
                .map(|pair| micros(pair[0], pair[1]) as u64),
        );
        self.delivery_micros.extend(&observed.deliveries);
    }
}

fn client(net: &Net) -> Client<TcpConnector<Net>> {
    Client::builder()
        .connector(TcpConnector::new(net.clone()))
        .build()
        .expect("the network says which runtime it is on")
}

/// When the operations of a load start, and for how long.
#[derive(Clone, Copy)]
struct Timing {
    /// From when, and over how long, the clients open their connections before the load starts. Over no time, each
    /// connects with its first operation, so that all connect at once.
    connecting: Instant,
    connect_over: Duration,
    started: Instant,
    warm_up: Duration,
    run_for: Duration,
    /// Operations a second over all the clients, if they arrive on a schedule.
    offered: Option<u64>,
}

/// The clients of a load: how many, and over how long they open their connections before it starts.
#[derive(Clone, Copy, Debug)]
pub struct Clients {
    pub count: usize,
    pub connect_over: Duration,
}

impl From<usize> for Clients {
    /// Clients that connect as the load starts, all at once.
    fn from(count: usize) -> Self {
        Self {
            count,
            connect_over: Duration::ZERO,
        }
    }
}

/// The kind of thing that went wrong, from the text of a failure.
fn class_of(failure: &str) -> &'static str {
    let is = |needle: &str| failure.contains(needle);
    if failure.starts_with("status 503") {
        "shed"
    } else if failure.starts_with("status ") {
        "status"
    } else if is("Connection reset") {
        "reset"
    } else if is("Connection refused") {
        "refused"
    } else if is("Broken pipe")
        || is("connection closed")
        || is("canceled")
        || is("incomplete")
        || is("body is gone")
    {
        "closed"
    } else if is("deadline") || is("timed out") || is("did not finish") {
        "timeout"
    } else {
        "other"
    }
}

/// When arrival `number` of a load offered `rate` a second is due, counted from its start.
fn due(number: u64, rate: u64) -> Duration {
    Duration::from_nanos(number * 1_000_000_000 / rate)
}

async fn client_loop(
    runtime: RuntimeHandle,
    net: Net,
    way: Way,
    script: Arc<Script>,
    index: u64,
    active: u32,
    timing: Timing,
) -> Seen {
    let client = client(&net);
    let end = timing.started + timing.run_for;
    let mut seen = Seen::default();
    let mut turn = index;
    let pace = if script.workload.closes() {
        CLOSING_INTERVAL * active
    } else {
        Duration::ZERO
    };
    // Open the connection with one operation, in its turn, and wait for the rest.
    if !timing.connect_over.is_zero()
        && !script.workload.closes()
        && let Way::Http(addr) = &way
    {
        let turn_at = timing
            .connect_over
            .mul_f64(index as f64 / f64::from(active));
        runtime.sleep_until(timing.connecting + turn_at).await;
        let id = (index as i64 + 1) * CLIENT_IDS;
        let mut observed = Observed::default();
        let (workload, exchange) = (script.workload, &script.usual);
        match operate(
            &runtime,
            &client,
            *addr,
            workload,
            exchange,
            id,
            &mut observed,
        )
        .await
        {
            Ok(()) => seen.passed += 1,
            Err(failure) => seen.fail(failure),
        }
        runtime.sleep_until(timing.started).await;
    }
    for sent in 0.. {
        // The time the operation's latency counts from: its scheduled arrival, or now.
        let began = match timing.offered {
            Some(rate) => timing.started + due(index + sent * u64::from(active), rate),
            None => runtime.now(),
        };
        if began >= end {
            break;
        }
        // Returns at once for an arrival that is already due, whose wait then counts in its latency.
        if timing.offered.is_some() {
            runtime.sleep_until(began).await;
        }
        turn += 1;
        let exchange = match &script.long {
            Some(long) if turn.is_multiple_of(LONG_EVERY) => long,
            _ => &script.usual,
        };
        let id = (index as i64 + 1) * CLIENT_IDS + (turn * BATCH as u64) as i64;
        let mut observed = Observed::default();
        let sent_at = runtime.now();
        let outcome = match &way {
            Way::Http(addr) => {
                let (workload, observed) = (script.workload, &mut observed);
                operate(&runtime, &client, *addr, workload, exchange, id, observed).await
            }
            Way::Direct(service) => {
                let outcome = dispatch(service, exchange, id, &mut observed).await;
                service.counters.meter.served.fetch_add(1, Ordering::SeqCst);
                outcome
            }
        };
        match outcome {
            Ok(()) => {
                let measured = began >= timing.started + timing.warm_up;
                seen.take(&observed, began, sent_at, runtime.now(), measured);
            }
            Err(failure) => {
                seen.fail(failure);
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

/// The body of the server's answer to `GET path`.
async fn get(runtime: &RuntimeHandle, net: &Net, addr: SocketAddr, path: &str) -> Option<String> {
    let request = Request::builder()
        .uri(format!("http://{addr}{path}"))
        .body(Body::empty())
        .expect("a request");
    let options = SendOptions {
        deadline: Some(runtime.now() + REQUEST_LIMIT),
        cancel: None,
    };
    let response = client(net).send(request, options).await.ok()?;
    if response.status() != StatusCode::OK {
        return None;
    }
    let body = response.into_body().collect(64 << 20).await.ok()?;
    String::from_utf8(body.to_vec()).ok()
}

/// Asks the server at `addr` what its handlers have done and what its process has spent.
pub async fn stats(runtime: &RuntimeHandle, net: &Net, addr: SocketAddr) -> Option<(Stats, Usage)> {
    let answer = get(runtime, net, addr, "/stats").await?;
    let mut numbers = answer
        .split(' ')
        .map_while(|number| number.parse::<u64>().ok());
    let stats = Stats {
        live: numbers.next()?,
        entered: numbers.next()?,
        released: numbers.next()?,
        notified: numbers.next()?,
    };
    Some((stats, Usage::parse(&mut numbers)?))
}

async fn stats_of(runtime: &RuntimeHandle, net: &Net, way: &Way) -> Option<(Stats, Usage)> {
    match way {
        Way::Http(addr) => stats(runtime, net, *addr).await,
        Way::Direct(service) => Some((service.counters.read(), service.counters.meter.sample())),
    }
}

/// When the server dropped each handler that was waiting for a client, by the key of the operation.
async fn releases(
    runtime: &RuntimeHandle,
    net: &Net,
    addr: SocketAddr,
) -> Option<HashMap<i64, u64>> {
    get(runtime, net, addr, "/releases")
        .await?
        .lines()
        .map(|line| {
            let (key, at) = line.split_once(' ')?;
            Some((key.parse().ok()?, at.parse().ok()?))
        })
        .collect()
}

/// Runs `active` clients of `workload` against `target`, each on its own connection if there is one. With `offered`,
/// that many operations a second arrive, shared among the clients. Nothing else may use the server meanwhile.
pub async fn drive(
    net: Net,
    target: Target,
    workload: Workload,
    clients: impl Into<Clients>,
    offered: Option<u64>,
    warm_up: Duration,
    run_for: Duration,
) -> Report {
    let runtime = net.runtime().expect("a network belongs to a runtime");
    let Clients {
        count,
        connect_over,
    } = clients.into();
    let active = workload.clients(count);
    let script = Arc::new(script(workload).await);
    let way = match target {
        Target::Http(addr) => Way::Http(addr),
        Target::Direct => Way::Direct(Service::new(None, None)),
    };
    let before = stats_of(&runtime, &net, &way).await.map(|(stats, _)| stats);
    // A moment ahead, so that every client is waiting when the first arrival is due.
    let connecting = runtime.now();
    let settle = if connect_over.is_zero() {
        Duration::from_millis(10)
    } else {
        Duration::from_millis(500)
    };
    let timing = Timing {
        connecting,
        connect_over,
        started: connecting + connect_over + settle,
        warm_up,
        run_for,
        offered,
    };
    // What the server does and spends is sampled where the measured latencies begin and where the schedule ends.
    let window = runtime.spawn({
        let (runtime, net, way) = (runtime.clone(), net.clone(), way.clone());
        async move {
            runtime.sleep_until(timing.started + timing.warm_up).await;
            let from = stats_of(&runtime, &net, &way).await;
            runtime.sleep_until(timing.started + timing.run_for).await;
            let to = stats_of(&runtime, &net, &way).await;
            from.zip(to).map(|((_, from), (_, to))| to.since(from))
        }
    });
    let clients: Vec<_> = (0..active as u64)
        .map(|index| {
            runtime.spawn(client_loop(
                runtime.clone(),
                net.clone(),
                way.clone(),
                Arc::clone(&script),
                index,
                active as u32,
                timing,
            ))
        })
        .collect();
    let mut report = Report::default();
    let mut frames = 0;
    let mut gave_up = Vec::new();
    for client in clients {
        match client.await {
            Ok(seen) => {
                report.samples.extend(seen.samples);
                report.micros.extend(seen.micros);
                report.service_micros.extend(seen.service_micros);
                report.first_micros.extend(seen.first_micros);
                report.gap_micros.extend(seen.gap_micros);
                report.delivery_micros.extend(seen.delivery_micros);
                gave_up.extend(seen.gave_up);
                frames += seen.frames;
                report.passed += seen.passed;
                report.failures += seen.failures;
                for (class, count) in seen.classes {
                    *report.classes.entry(class).or_default() += count;
                }
                report.first_failure = report.first_failure.or(seen.first_failure);
            }
            Err(error) => {
                report.failures += 1;
                report.first_failure.get_or_insert(error.to_string());
            }
        }
    }
    report.micros.sort_unstable();
    report.service_micros.sort_unstable();
    report.first_micros.sort_unstable();
    report.gap_micros.sort_unstable();
    report.delivery_micros.sort_unstable();
    report.usage = window.await.ok().flatten();
    report.operations = report.micros.len() as u64;
    // A server that falls behind an offered rate answers past the end, and that time counts against it.
    let finished = runtime
        .now()
        .saturating_duration_since(timing.started + warm_up);
    let measured = run_for
        .saturating_sub(warm_up)
        .max(if offered.is_some() {
            finished
        } else {
            Duration::ZERO
        })
        .as_secs_f64()
        .max(0.001);
    report.per_second = (report.operations as f64 / measured) as u64;
    report.frames_per_second = (frames as f64 / measured) as u64;
    runtime
        .sleep_until(runtime.now() + Duration::from_secs(1))
        .await;
    report.server = before
        .zip(stats_of(&runtime, &net, &way).await)
        .map(|(before, (after, _))| Stats {
            live: after.live,
            entered: after.entered - before.entered,
            released: after.released - before.released,
            notified: after.notified - before.notified,
        });
    if let Way::Http(addr) = way
        && !gave_up.is_empty()
    {
        let released = releases(&runtime, &net, addr).await.unwrap_or_default();
        for (key, left, measured) in gave_up {
            match released.get(&key) {
                Some(at) if measured => {
                    let micros = at.saturating_sub(left) / 1_000;
                    report.release_micros.push(micros);
                    report.samples.push(Sample {
                        kind: "release",
                        at_ns: left,
                        micros,
                    });
                }
                Some(_) => {}
                None if measured => report.unreleased += 1,
                // No handler ran for it, or the counts that `verify` compares would not add up.
                None => report.unstarted += 1,
            }
        }
        report.release_micros.sort_unstable();
    }
    report
}

/// The latency at `fraction` of the way through the ascending `sorted`, or zero if nothing was measured.
pub fn percentile(sorted: &[u64], fraction: f64) -> u64 {
    let index = (sorted.len().saturating_sub(1) as f64 * fraction).round() as usize;
    sorted.get(index).copied().unwrap_or(0)
}

/// How long after the window [`follow`] waits for the events that were due inside it.
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// What [`follow`] read.
#[derive(Debug, Default)]
pub struct Followed {
    /// Events due after the warm-up and before the end.
    pub events: u64,
    /// How many of those were still on their way at the end, and were waited for.
    pub outstanding: u64,
    /// Streams that had not sent everything due within [`DRAIN_LIMIT`]. What they still owed, like what a failed
    /// stream owed, is in no other figure.
    pub unfinished: u64,
    /// How long each of those was on its way, in microseconds, ascending.
    pub delivery_micros: Vec<u64>,
    /// How long after it was due the server's timer woke to send each of those, in microseconds, ascending.
    pub late_micros: Vec<u64>,
    /// How long after it was due each of those was read: the same event's lateness and delivery added, ascending.
    pub due_micros: Vec<u64>,
    /// Streams that did not stay open and in order to the end.
    pub failures: u64,
    pub first_failure: Option<String>,
}

/// Holds `streams` live streams open for `run_for`, opened evenly over `open_over`. A stream fails if it is refused,
/// ends, skips or repeats an event, or has had none for three intervals when the time is up. An event counts by when
/// it was due, so one that is still on its way at the end is waited for and not left out.
pub async fn follow(
    net: Net,
    addr: SocketAddr,
    streams: usize,
    open_over: Duration,
    warm_up: Duration,
    run_for: Duration,
) -> Followed {
    let runtime = RuntimeHandle::current();
    let end = runtime.now() + run_for;
    let started = monotonic_ns();
    let window = Window {
        from: started + warm_up.as_nanos() as u64,
        until: started + run_for.as_nanos() as u64,
    };
    let tasks: Vec<_> = (0..streams)
        .map(|index| {
            let net = net.clone();
            let opens = runtime.now() + open_over.mul_f64(index as f64 / streams as f64);
            runtime.spawn(async move {
                let mut read = Vec::new();
                let runtime = RuntimeHandle::current();
                runtime.sleep_until(opens).await;
                let mut tail = Tail::default();
                let failure = follow_one(&runtime, &net, addr, end, window, &mut read, &mut tail)
                    .await
                    .err();
                (read, tail, failure)
            })
        })
        .collect();
    let mut followed = Followed::default();
    for task in tasks {
        match task.await {
            Ok((read, tail, failure)) => {
                followed.events += read.len() as u64;
                followed.outstanding += tail.outstanding;
                followed.unfinished += u64::from(tail.unfinished);
                for (delivery, late) in read {
                    followed.delivery_micros.push(delivery);
                    followed.late_micros.push(late);
                    followed.due_micros.push(late + delivery);
                }
                if let Some(failure) = failure {
                    followed.failures += 1;
                    followed.first_failure.get_or_insert(failure);
                }
            }
            Err(error) => {
                followed.failures += 1;
                followed.first_failure.get_or_insert(error.to_string());
            }
        }
    }
    followed.delivery_micros.sort_unstable();
    followed.late_micros.sort_unstable();
    followed.due_micros.sort_unstable();
    followed
}

/// The due times that are measured, in [`monotonic_ns`].
#[derive(Clone, Copy)]
struct Window {
    from: u64,
    until: u64,
}

/// What one stream still owed when its time was up.
#[derive(Default)]
struct Tail {
    outstanding: u64,
    unfinished: bool,
}

async fn follow_one(
    runtime: &RuntimeHandle,
    net: &Net,
    addr: SocketAddr,
    end: Instant,
    window: Window,
    read: &mut Vec<(u64, u64)>,
    tail: &mut Tail,
) -> Result<(), Failure> {
    let client = client(net);
    let message = Request::builder()
        .method(Method::POST)
        .uri(format!("http://{addr}/rpc/live"))
        .body(Body::from(String::new()))
        .expect("a request");
    let options = SendOptions {
        deadline: None,
        cancel: None,
    };
    let response = runtime
        .timeout(REQUEST_LIMIT, client.send(message, options))
        .await
        .map_err(|_| "no response in time".to_owned())?
        .map_err(|error| chain(&error))?;
    if response.status() != StatusCode::OK {
        return Err(format!("status {}", response.status()));
    }
    let mut body = response.into_body();
    let mut decoder = Decoder::new();
    let (mut next, mut last) = (0, runtime.now());
    // Set once the time is up: the stream is then read on until it has sent everything that was due.
    let mut draining = false;
    'reading: loop {
        let until = if draining { end + DRAIN_LIMIT } else { end };
        let left = until.saturating_duration_since(runtime.now());
        let frame = runtime
            .timeout(
                left,
                poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)),
            )
            .await;
        let Ok(frame) = frame else {
            if draining {
                tail.unfinished = true;
                break;
            }
            if end.saturating_duration_since(last) > 3 * LIVE_EVERY {
                return Err("the stream fell silent".to_owned());
            }
            draining = true;
            continue;
        };
        let frame = frame
            .ok_or_else(|| "the stream ended".to_owned())?
            .map_err(|error| error.to_string())?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        for item in decoder.push(data).map_err(|error| error.to_string())? {
            let Item::Event(event) = item else { continue };
            let now = monotonic_ns();
            let sent: Value =
                serde_json::from_str(&event.data).map_err(|error| error.to_string())?;
            if sent["seq"].as_u64() != Some(next) {
                return Err(format!("event {next} was {}", event.data));
            }
            next += 1;
            last = runtime.now();
            let at = sent["at"].as_u64().ok_or("an event without its time")?;
            let late = sent["late"]
                .as_u64()
                .ok_or("an event without its lateness")?;
            let due = at.saturating_sub(late * 1_000);
            if due >= window.until {
                break 'reading;
            }
            if due >= window.from {
                read.push((now.saturating_sub(at) / 1_000, late));
                tail.outstanding += u64::from(now >= window.until);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_call_is_classed_by_its_method_however_it_is_spaced() {
        assert_eq!(
            class_by_method(r#"{"jsonrpc": "2.0", "id": 1, "method": "work"}"#),
            Some(TaskClass::Cpu)
        );
        assert_eq!(
            class_by_method(r#"{"method": "status"}"#),
            Some(TaskClass::Control)
        );
        assert_eq!(
            class_by_method(r#"{"method":"echo","params":{"method":"work"}}"#),
            None
        );
        // A name written with an escape is the same name, and only an object names a method.
        assert_eq!(
            class_by_method(r#"{"method":"w\u006frk"}"#),
            Some(TaskClass::Cpu)
        );
        for unnamed in [
            r#"[{"method":"work"}]"#,
            r#"["work"]"#,
            r#"{"method":1}"#,
            r#"{"id":1}"#,
            r#"{"method":"work""#,
        ] {
            assert_eq!(class_by_method(unnamed), None, "{unnamed}");
        }
    }

    use super::*;

    #[test]
    fn computation_sent_elsewhere_stops_with_its_request() {
        let serving = Runtime::builder()
            .worker_threads(1)
            .build()
            .expect("a runtime");
        let other = Runtime::builder()
            .worker_threads(1)
            .build()
            .expect("a runtime");
        let (compute, timer) = (other.handle(), serving.handle());
        serving.block_on(async {
            let held = Arc::new(());
            let kept = Arc::clone(&held);
            let work = async move {
                let _kept = kept;
                pending::<()>().await;
            };
            let mut waiting = Box::pin(computed(Some(&compute), work));
            poll_fn(|cx| {
                assert!(waiting.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            drop(waiting);
            let limit = timer.now() + Duration::from_secs(5);
            while Arc::strong_count(&held) > 1 {
                assert!(timer.now() < limit, "the computation is still there");
                yield_now().await;
            }
        });
    }
    use std::pin::pin;
    use std::task::Waker;
    use turul_rt::Runtime;

    const ID: i64 = 3_000_000_120;

    fn data(id: i64, number: u32) -> String {
        format!("data: {}\n\n", frame(id, number))
    }

    fn whole(id: i64) -> Vec<String> {
        (1..=FRAMES).map(|number| data(id, number)).collect()
    }

    /// Whether a stream with `events` on the wire passes as the answer to [`ID`] of `workload`, and what it showed.
    fn read_as(workload: Workload, events: &[String], leave: bool) -> Result<Observed, Failure> {
        let runtime = Runtime::builder()
            .worker_threads(1)
            .build()
            .expect("a runtime");
        let handle = runtime.handle();
        runtime.block_on(async {
            let script = script(workload).await;
            let Answer::Stream(expected) = &script.usual.answer else {
                panic!("a stream is answered with frames");
            };
            let mut observed = Observed::default();
            let body = Body::from(events.concat());
            read_events(&handle, expected, ID, body, leave, &mut observed).await?;
            Ok(observed)
        })
    }

    fn read(events: &[String], leave: bool) -> Result<u32, Failure> {
        read_as(Workload::Stream, events, leave).map(|observed| observed.frames)
    }

    #[test]
    fn a_stamped_stream_must_be_the_same_messages_with_their_times() {
        let sent = |id, number| {
            let mut message = frame(id, number);
            if number == FRAMES {
                message["result"]["at"] = json!(monotonic_ns());
            } else {
                let at = monotonic_ns();
                message["params"]["at"] = json!(at);
            }
            format!("data: {message}\n\n")
        };
        let whole: Vec<String> = (1..=FRAMES).map(|number| sent(ID, number)).collect();
        let observed = read_as(Workload::Ticks, &whole, false).expect("every frame");
        assert_eq!(observed.deliveries.len(), FRAMES as usize);

        let mut swapped = whole.clone();
        swapped.swap(3, 4);
        let mut another_request = whole.clone();
        another_request[7] = sent(ID + 1, 8);
        let mut unstamped = whole.clone();
        unstamped[2] = data(ID, 3);
        for (what, events) in [
            ("two frames swapped", swapped),
            ("another request's frame", another_request),
            ("a frame with no time", unstamped),
        ] {
            assert!(read_as(Workload::Ticks, &events, false).is_err(), "{what}");
        }
    }

    #[test]
    fn only_the_whole_stream_in_order_passes() {
        assert_eq!(read(&whole(ID), false), Ok(FRAMES));

        let mut missing = whole(ID);
        missing.remove(2);
        let mut swapped = whole(ID);
        swapped.swap(3, 4);
        let mut repeated = whole(ID);
        repeated.push(data(ID, FRAMES));
        let mut unfinished = whole(ID);
        unfinished.pop();
        let mut another_request = whole(ID);
        another_request[7] = data(ID + 1, 8);
        let mut partial = whole(ID);
        partial.push("data: {".to_owned());
        let mut commented = whole(ID);
        commented.insert(1, ": keep-alive\n\n".to_owned());
        let mut named = whole(ID);
        named[0] = format!("event: progress\n{}", named[0]);

        for (what, events) in [
            ("a frame missing", missing),
            ("two frames swapped", swapped),
            ("the result twice", repeated),
            ("no result", unfinished),
            ("another request's frame", another_request),
            ("half an event at the end", partial),
            ("a line that is not a frame", commented),
            ("a field that was not sent", named),
        ] {
            assert!(read(&events, false).is_err(), "{what}");
        }
    }

    #[test]
    fn a_stream_left_early_must_start_with_the_first_frame() {
        assert_eq!(read(&[data(ID, 1)], true), Ok(1));
        assert!(read(&[data(ID, 2)], true).is_err());
        assert!(read(&[data(ID, 1), data(ID, 2)], true).is_err());
        assert!(read(&[], true).is_err());
    }

    #[test]
    fn a_reply_to_another_request_fails() {
        let runtime = Runtime::builder()
            .worker_threads(1)
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            for workload in [Workload::Concurrent, Workload::Batch, Workload::Mixed] {
                let script = script(workload).await;
                let Answer::Reply(reply) = &script.usual.answer else {
                    panic!("{workload:?} is answered with a reply");
                };
                let got = reply.render(ID);
                assert_eq!(replied(got.as_bytes(), reply, ID), Ok(()));
                assert!(replied(got.as_bytes(), reply, ID + 1).is_err());
            }
        });
    }

    #[test]
    fn a_run_counts_only_if_everything_is_accounted_for() {
        let good = || Report {
            operations: 3,
            passed: 4,
            server: Some(Stats {
                live: 0,
                entered: 4,
                released: 4,
                notified: 4,
            }),
            usage: Some(Usage {
                served: 3,
                ..Usage::default()
            }),
            ..Report::default()
        };
        for workload in [Workload::Cancel, Workload::Disconnect, Workload::Notify] {
            assert_eq!(good().verify(workload), Ok(()), "{workload:?}");
        }
        let server = good().server.expect("counts");
        let cases = [
            (
                "a failure",
                Report {
                    failures: 1,
                    ..good()
                },
            ),
            (
                "a window of unknown cost",
                Report {
                    usage: None,
                    ..good()
                },
            ),
            (
                "a release not reported",
                Report {
                    unreleased: 1,
                    ..good()
                },
            ),
            (
                "nothing measured",
                Report {
                    operations: 0,
                    ..good()
                },
            ),
            (
                "unknown",
                Report {
                    server: None,
                    ..good()
                },
            ),
            (
                "a handler left in flight",
                Report {
                    server: Some(Stats { live: 1, ..server }),
                    ..good()
                },
            ),
            (
                "a handler never released",
                Report {
                    server: Some(Stats {
                        released: 3,
                        ..server
                    }),
                    ..good()
                },
            ),
            (
                "a request that reached no handler",
                Report {
                    server: Some(Stats {
                        entered: 3,
                        released: 3,
                        ..server
                    }),
                    ..good()
                },
            ),
        ];
        for (what, report) in cases {
            assert!(report.verify(Workload::Cancel).is_err(), "{what}");
        }
        // A client of the unmeasured first second that left before its request reached a handler: nothing to release,
        // as long as the handlers that did run and these add up to the operations.
        let early = |unstarted| Report {
            unstarted,
            server: Some(Stats {
                entered: 3,
                released: 3,
                ..server
            }),
            ..good()
        };
        assert_eq!(early(1).verify(Workload::Cancel), Ok(()));
        assert!(early(2).verify(Workload::Cancel).is_err(), "one too many");
        let lost = Report {
            server: Some(Stats {
                notified: 3,
                ..server
            }),
            ..good()
        };
        assert!(lost.verify(Workload::Notify).is_err());
    }

    /// What tells the producers apart: who wakes the task that asks for a stream's frames.
    #[test]
    fn each_stream_producer_is_woken_as_it_says() {
        struct Count(AtomicUsize);
        impl std::task::Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let runtime = turul_rt::Runtime::builder()
            .current_thread()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            let streamer = Streamer(Arc::default());
            // The method, whether the first ask is answered at once, and the wakes that ask itself causes.
            for (method, at_once, own_wakes) in [
                ("stream", false, 1),
                ("stream-ready", true, 0),
                ("stream-woken", false, 0),
            ] {
                let mut frames = streamer
                    .handle_streaming(method, None, None, RequestId::Number(1))
                    .await;
                let count = Arc::new(Count(AtomicUsize::new(0)));
                let waker = Waker::from(Arc::clone(&count));
                let first = frames.as_mut().poll_next(&mut Context::from_waker(&waker));
                assert_eq!(first.is_ready(), at_once, "{method}");
                assert_eq!(count.0.load(Ordering::SeqCst), own_wakes, "{method}");
                if !at_once && own_wakes == 0 {
                    // Another task hands the frame over, and that wakes the one that asked.
                    for _ in 0..100 {
                        yield_now().await;
                    }
                    assert_eq!(count.0.load(Ordering::SeqCst), 1, "{method}");
                }
                let mut sent = usize::from(first.is_ready());
                while poll_fn(|cx| frames.as_mut().poll_next(cx)).await.is_some() {
                    sent += 1;
                }
                assert_eq!(sent, FRAMES as usize, "{method}");
            }
        });
    }

    #[test]
    fn slicing_yields_between_slices_and_keeps_the_result() {
        for (slice, expected) in [(0, 0), (3, 3), (10, 0)] {
            let mut work = pin!(compute_in_slices(10, slice));
            let mut context = Context::from_waker(Waker::noop());
            let mut yields = 0;
            let hash = loop {
                match work.as_mut().poll(&mut context) {
                    Poll::Ready(hash) => break hash,
                    Poll::Pending => yields += 1,
                }
            };
            assert_eq!((hash, yields), (compute(10), expected), "slice {slice}");
        }
    }
}
