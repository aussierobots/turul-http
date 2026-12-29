use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_io::{AsyncRead, AsyncWrite};
use http::{Request, Response, StatusCode, header};
use http_body::{Frame, SizeHint};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use turul_rt_core::{BoxFuture, CancellationToken, JoinHandle, RuntimeHandle, TaskScope};

use super::bridge::Io;
use super::race::{Either, race};
use super::timer::ConnectionTimer;
use crate::context::{RequestEnd, ServerScopes};
use crate::drain::{Connection, Connections};
use crate::io::runtime_for;
use crate::places::{Place, Places};
use crate::socket::SocketState;
use crate::unread::{Duty, Unread, poll_read};
use crate::{Acceptor, ConnectionInfo};
use crate::{Body, BodyError, Handler, Limits, RequestContext, RequestId};

/// How a server behaves. The defaults suit a server behind a front end.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub limits: Limits,
    /// Time allowed until a handler has produced its response head, after which the server answers 503. `None`
    /// leaves the handler unbounded.
    pub request_timeout: Option<Duration>,
    /// Time allowed for a client to send a request head after connecting or after its previous response.
    pub header_read_timeout: Option<Duration>,
    /// Time a connection's socket may take nothing while the server has bytes waiting for it, after which the
    /// connection is dropped and its requests cancelled. `None` leaves it unbounded. It bounds a peer that has stopped
    /// reading, not a response with nothing to send, and not a TLS handshake under `tls::TlsListener`, which
    /// `header_read_timeout` bounds. The server sees what the socket takes, not what the peer reads, so a reader so
    /// slow that the socket takes nothing for this long is dropped too. Under another [`Acceptor`] that does its own
    /// TLS only a completed write or flush can be seen, and its slow readers need a longer time.
    ///
    /// The default, 30 seconds, is provisional.
    pub write_timeout: Option<Duration>,
    /// Time a request body may sit with nobody taking it once a streaming response has begun, after which the
    /// connection is dropped and its requests cancelled. `None` leaves it unbounded, and a client that leaves such a
    /// stream silent is then not noticed until shutdown.
    ///
    /// The clock runs while the body has not been read to its end and no reader is waiting for more of it, and starts
    /// again each time the reader takes a frame. It is no limit on a stream's silence: a request without a body, or
    /// whose body was read, has no clock. A body the handler drops is read and discarded, up to
    /// `Limits::max_body_bytes`, so ignoring one costs a stream nothing.
    ///
    /// The default, 30 seconds, is provisional.
    pub unread_body_timeout: Option<Duration>,
    pub keep_alive: bool,
    /// The most connections served at once. A connection that arrives while the server is at the limit is accepted
    /// and closed at once, so it holds no descriptor for long and its client sees the close, not a status; one that
    /// arrives with `limit - 1` connections served is served. `Some(0)` serves none and `None` leaves the count
    /// unbounded. Rejected connections are not counted, and a place freed by a closing connection is taken again.
    ///
    /// The default, 1,024, is chosen, not measured: each connection holds up to 64 KiB of scratch buffer besides
    /// hyper's own buffers, so the scratch buffers alone come to at most 64 MiB at the cap. Raise it with the
    /// process's descriptor limit, which must stay above it, or accepts fail with a descriptor error and are retried.
    pub max_connections: Option<usize>,
    /// The most handlers running at once, from dispatch until the response head. A request over it is answered `503`
    /// without the handler being called. It refuses by arrival order, control requests among them: an application that
    /// needs those served sets no limit, or serves them on another listener. `None`, the default, leaves it unbounded.
    pub max_handlers: Option<usize>,
    /// The most streaming responses at once: those whose body has no size known when the head is ready. A handler asks
    /// for its place before it acts, with [`RequestContext::reserve_stream`]; one that streams without asking, over the
    /// limit, is answered `503` after what it has done. `None`, the default, leaves it unbounded.
    pub max_streams: Option<usize>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            request_timeout: None,
            header_read_timeout: Some(Duration::from_secs(30)),
            write_timeout: Some(Duration::from_secs(30)),
            unread_body_timeout: Some(Duration::from_secs(30)),
            keep_alive: true,
            max_connections: Some(1024),
            max_handlers: None,
            max_streams: None,
        }
    }
}

struct Shared {
    runtime: RuntimeHandle,
    config: Config,
    /// The server's scope and shutdown token.
    scopes: Arc<ServerScopes>,
    connections: Arc<Connections>,
    next_request: AtomicU64,
    handlers: Option<Arc<Places>>,
}

impl Shared {
    /// The accept loop is the only place a connection is added, so a count read here cannot rise before the connection
    /// is counted.
    fn at_capacity(&self) -> bool {
        self.config
            .max_connections
            .is_some_and(|limit| self.connections.count() >= limit)
    }
}

/// A running HTTP/1.1 server. Dropping it stops it at once; [`Server::shutdown`] stops it gracefully.
pub struct Server {
    local_addr: SocketAddr,
    shared: Arc<Shared>,
    scope: TaskScope,
    /// The accept loop's result is read once, by `failed` or by `shutdown`; `None` once it has been.
    accept: Option<JoinHandle<io::Result<()>>>,
}

/// What a [`Server`] is started from. It needs a listener and a handler; the settings default to [`Config::default`],
/// and the runtime to the one the listener belongs to.
#[must_use]
pub struct ServerBuilder<L = (), H = ()> {
    listener: L,
    handler: H,
    config: Config,
    runtime: Option<RuntimeHandle>,
}

impl<L, H> ServerBuilder<L, H> {
    pub fn listener<T: Acceptor>(self, listener: T) -> ServerBuilder<T, H> {
        ServerBuilder {
            listener,
            handler: self.handler,
            config: self.config,
            runtime: self.runtime,
        }
    }

    pub fn handler<T: Handler>(self, handler: T) -> ServerBuilder<L, T> {
        ServerBuilder {
            listener: self.listener,
            handler,
            config: self.config,
            runtime: self.runtime,
        }
    }

    pub fn config(mut self, config: Config) -> Self {
        self.config = config;
        self
    }

    /// The runtime to serve on. A listener that belongs to another one is refused.
    pub fn runtime(mut self, runtime: &RuntimeHandle) -> Self {
        self.runtime = Some(runtime.clone());
        self
    }
}

impl<L: Acceptor, H: Handler> ServerBuilder<L, H> {
    /// Starts serving. It fails when the listener has no address, or when which runtime to serve on is not settled.
    pub fn build(self) -> io::Result<Server> {
        let zero = Some(Duration::ZERO);
        if [
            self.config.request_timeout,
            self.config.header_read_timeout,
            self.config.write_timeout,
            self.config.unread_body_timeout,
        ]
        .contains(&zero)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a timeout of no time would refuse everything; `None` is no timeout",
            ));
        }
        let runtime = runtime_for(self.runtime, self.listener.runtime())?;
        Server::start(self.listener, self.handler, self.config, &runtime)
    }
}

impl Server {
    pub fn builder() -> ServerBuilder {
        ServerBuilder {
            listener: (),
            handler: (),
            config: Config::default(),
            runtime: None,
        }
    }

    fn start<L: Acceptor, H: Handler>(
        listener: L,
        handler: H,
        config: Config,
        runtime: &RuntimeHandle,
    ) -> io::Result<Server> {
        let local_addr = listener.local_addr()?;
        let scope = runtime.scope();
        let shared = Arc::new(Shared {
            runtime: runtime.clone(),
            config,
            scopes: Arc::new(ServerScopes {
                scope: scope.handle(),
                shutdown: CancellationToken::new(),
                streams: config.max_streams.map(Places::new),
            }),
            connections: Arc::new(Connections::new()),
            next_request: AtomicU64::new(1),
            handlers: config.max_handlers.map(Places::new),
        });
        let accept = scope.spawn(accept_loop(
            listener,
            Arc::new(handler),
            Arc::clone(&shared),
        ));
        Ok(Server {
            local_addr,
            shared,
            scope,
            accept: Some(accept),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Resolves with the error that ended the accept loop, which only a fatal accept error does. The error is delivered
    /// once: a later call, and a call after a panic in `accept`, never resolve.
    pub async fn failed(&mut self) -> io::Error {
        if let Some(accept) = self.accept.as_mut() {
            let ended = accept.await;
            self.accept = None;
            if let Ok(Err(error)) = ended {
                return error;
            }
        }
        std::future::pending().await
    }

    /// Stops accepting, lets requests in flight finish for up to `grace`, then cancels what is left. Streams that
    /// watch [`RequestContext::shutdown`] end at once.
    pub async fn shutdown(mut self, grace: Duration) {
        let shared = &self.shared;
        shared.scopes.shutdown.cancel();
        // The accept loop owns the listener; once it has ended no new connection is accepted or left in the backlog.
        if let Some(accept) = self.accept.as_mut() {
            let _ = accept.await;
        }
        let deadline = shared.runtime.now() + grace;
        let _ = race(
            shared.connections.idle(),
            shared.runtime.sleep_until(deadline),
        )
        .await;
        self.scope.cancel();
    }
}

/// Whether an accept error is the connection's, or a passing shortage, and the loop carries on.
fn retryable(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        ConnectionAborted | ConnectionReset | Interrupted | WouldBlock | TimedOut
    ) || matches!(error.raw_os_error(), Some(23 | 24))
}

async fn accept_loop<L: Acceptor, H: Handler>(
    listener: L,
    handler: Arc<H>,
    shared: Arc<Shared>,
) -> io::Result<()> {
    loop {
        let accepted = match race(shared.scopes.shutdown.cancelled(), listener.accept()).await {
            Either::First(()) => return Ok(()),
            Either::Second(accepted) => accepted,
        };
        match accepted {
            Ok((io, ..)) if shared.at_capacity() => drop(io),
            Ok((io, peer, info)) => {
                let counted = Connections::admit(&shared.connections);
                shared.scopes.scope.spawn(serve(
                    io,
                    peer,
                    info,
                    Arc::clone(&handler),
                    Arc::clone(&shared),
                    counted,
                ));
            }
            Err(error) if retryable(&error) => {
                shared
                    .runtime
                    .sleep_until(shared.runtime.now() + Duration::from_millis(50))
                    .await;
            }
            Err(error) => return Err(error),
        }
    }
}

async fn serve<I, H>(
    io: I,
    peer: SocketAddr,
    info: ConnectionInfo,
    handler: Arc<H>,
    shared: Arc<Shared>,
    _counted: Connection,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    H: Handler,
{
    let abort = CancellationToken::new();
    let limits = shared.config.limits;
    let timer = ConnectionTimer::new(shared.runtime.clone());
    // `TlsListener` reports what its socket does; for any other connection the stream given here is watched.
    let beneath = info.known().map(|known| Arc::clone(&known.socket));
    let watched = (beneath.is_none()
        && (shared.config.write_timeout.is_some() || shared.config.unread_body_timeout.is_some()))
    .then(Arc::<SocketState>::default);
    let mut stall = Stall::new(
        shared.config.write_timeout,
        beneath.clone().or_else(|| watched.clone()),
        &timer,
    );
    let current = Current::default();
    let mut unread = shared.config.unread_body_timeout.map(|limit| Watch {
        limit,
        current: Arc::clone(&current),
        timer: timer.clone(),
        socket: beneath.clone().or_else(|| watched.clone()),
        of: None,
        draining: None,
        drained: 0,
        max: limits.max_body_bytes,
        clock: None,
    });
    let service = Service {
        current,
        handler,
        shared: Arc::clone(&shared),
        peer,
        info,
        abort: abort.clone(),
        timer: timer.clone(),
    };
    let connection = http1::Builder::new()
        .timer(timer)
        .header_read_timeout(shared.config.header_read_timeout)
        .max_headers(limits.max_headers)
        .max_header_size(limits.max_header_bytes)
        .keep_alive(shared.config.keep_alive)
        .serve_connection(Io::watching(io, watched), service);
    let mut connection = pin!(connection);
    let mut shutdown = pin!(shared.scopes.shutdown.cancelled());
    let mut aborted = pin!(abort.cancelled());
    let mut shutting_down = false;
    // An error here is the client's (reset, malformed request) and has no one to report to.
    let _ = poll_fn(|cx| {
        if !shutting_down && shutdown.as_mut().poll(cx).is_ready() {
            shutting_down = true;
            // A peer still in its TLS handshake has asked for nothing, and closing gracefully would wait on it.
            let handshaking = beneath
                .as_ref()
                .is_some_and(|socket| socket.handshaking.load(Ordering::Relaxed));
            if handshaking {
                return Poll::Ready(Ok(()));
            }
            connection.as_mut().graceful_shutdown();
        }
        if aborted.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Ok(()));
        }
        let polled = connection.as_mut().poll(cx);
        // Dropped, not shut down: shutting down would first write what the socket will not take.
        if polled.is_pending()
            && let Some(stall) = &mut stall
            && stall.poll(cx).is_ready()
        {
            return Poll::Ready(Ok(()));
        }
        if polled.is_pending()
            && let Some(unread) = &mut unread
            && unread.poll(cx).is_ready()
        {
            return Poll::Ready(Ok(()));
        }
        polled
    })
    .await;
}

/// Ready once a connection's socket has taken nothing for `limit` while bytes waited for it. The connection's own task
/// polls it, after the connection.
struct Stall {
    limit: Duration,
    socket: Arc<SocketState>,
    timer: ConnectionTimer,
    /// The wait under way, and what the socket had taken when it began.
    waiting: Option<(usize, super::timer::Sleep)>,
}

impl Stall {
    /// None without a limit, or without a socket that is watched.
    fn new(
        limit: Option<Duration>,
        socket: Option<Arc<SocketState>>,
        timer: &ConnectionTimer,
    ) -> Option<Self> {
        limit.zip(socket).map(|(limit, socket)| Self {
            limit,
            socket,
            timer: timer.clone(),
            waiting: None,
        })
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if !self.socket.blocked() || self.socket.handshaking.load(Ordering::Relaxed) {
            self.waiting = None;
            return Poll::Pending;
        }
        let taken = self.socket.taken();
        let (_, sleep) = match &mut self.waiting {
            Some(waiting) if waiting.0 == taken => waiting,
            waiting => {
                let deadline = hyper::rt::Timer::now(&self.timer) + self.limit;
                waiting.insert((taken, self.timer.until(deadline)))
            }
        };
        Pin::new(sleep).poll(cx)
    }
}

/// The body of the request the connection is serving, while it is watched.
type Current = Arc<Mutex<Option<Arc<Unread<Incoming>>>>>;

/// Ready once a request body has sat untaken for `limit` under a streaming response; meanwhile it reads away a body
/// that was dropped. The connection's own task polls it, after the connection.
struct Watch {
    limit: Duration,
    current: Current,
    timer: ConnectionTimer,
    /// What the socket takes. While it takes nothing of what the server has for it, the reader may be held back by the
    /// client and not by choice, and the write timeout is what bounds that.
    socket: Option<Arc<SocketState>>,
    /// The request the rest is about.
    of: Option<Arc<Unread<Incoming>>>,
    draining: Option<Incoming>,
    drained: usize,
    max: usize,
    clock: Option<(usize, super::timer::Sleep)>,
}

impl Watch {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(unread) = current.clone() else {
            return Poll::Pending;
        };
        drop(current);
        if !self.of.as_ref().is_some_and(|of| Arc::ptr_eq(of, &unread)) {
            self.of = Some(Arc::clone(&unread));
            (self.draining, self.drained, self.clock) = (None, 0, None);
        }
        loop {
            if self.drain(&unread, cx).is_ready() {
                return Poll::Ready(());
            }
            match unread.duty(cx.waker()) {
                // Dropped by now, on whatever thread its reader ran: read it, and ask again.
                Duty::Drain(body) => self.draining = Some(body),
                Duty::Time(stirred) => {
                    if self.socket.as_ref().is_some_and(|socket| socket.blocked()) {
                        self.clock = None;
                        return Poll::Pending;
                    }
                    let (_, sleep) = match &mut self.clock {
                        Some(clock) if clock.0 == stirred => clock,
                        clock => {
                            let deadline = hyper::rt::Timer::now(&self.timer) + self.limit;
                            clock.insert((stirred, self.timer.until(deadline)))
                        }
                    };
                    return Pin::new(sleep).poll(cx);
                }
                Duty::Over => {
                    (self.draining, self.clock) = (None, None);
                    return Poll::Pending;
                }
                Duty::Rest => {
                    self.clock = None;
                    return Poll::Pending;
                }
            }
        }
    }

    /// Reads what has arrived of a dropped body. Past the size limit it is let go, and counts as unread. Ready when the
    /// body fails, as when its client leaves: no reader is left to hear of it, and hyper would write on.
    fn drain(&mut self, unread: &Arc<Unread<Incoming>>, cx: &mut Context<'_>) -> Poll<()> {
        while let Some(body) = &mut self.draining {
            match poll_read(body, unread, cx) {
                Poll::Ready(Some(Ok(frame))) => {
                    self.drained += frame.data_ref().map_or(0, Bytes::len);
                    if self.drained > self.max {
                        self.draining = None;
                    }
                }
                Poll::Ready(Some(Err(_))) => return Poll::Ready(()),
                Poll::Ready(None) => self.draining = None,
                Poll::Pending => break,
            }
        }
        Poll::Pending
    }
}

struct Service<H> {
    current: Current,
    handler: Arc<H>,
    shared: Arc<Shared>,
    peer: SocketAddr,
    info: ConnectionInfo,
    abort: CancellationToken,
    timer: ConnectionTimer,
}

impl<H: Handler> hyper::service::Service<Request<Incoming>> for Service<H> {
    type Response = Response<Guarded>;
    type Error = Infallible;
    type Future = Responding;

    fn call(&self, request: Request<Incoming>) -> Self::Future {
        let limits = self.shared.config.limits;
        let declared = request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok());
        if declared.is_some_and(|length| length > limits.max_body_bytes) {
            let refused = status_response(StatusCode::PAYLOAD_TOO_LARGE, None);
            return Responding::Refused(Some(refused));
        }
        // Held until the response head, or until the request is given up.
        let handling = match &self.shared.handlers {
            Some(handlers) => match Places::take(handlers) {
                Some(place) => Some(place),
                None => {
                    let refused = status_response(StatusCode::SERVICE_UNAVAILABLE, None);
                    return Responding::Refused(Some(refused));
                }
            },
            None => None,
        };
        let deadline = self
            .shared
            .config
            .request_timeout
            .map(|timeout| self.shared.runtime.now() + timeout);
        let (parts, incoming) = request.into_parts();
        // Only a body still to be read is watched, so a request without one costs nothing.
        let unread = (self.shared.config.unread_body_timeout.is_some()
            && !http_body::Body::is_end_stream(&incoming))
        .then(|| {
            Unread::new(
                parts
                    .headers
                    .get(header::EXPECT)
                    .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"100-continue")),
            )
        });
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(&unread);
        let wire = Wire {
            incoming: Some(incoming),
            unread: unread.clone(),
        };
        let body = Body::wrap(wire).limited(limits.max_body_bytes);
        // The request lasts while the service future holds `request_end`, and then while the response body does. When
        // hyper drops them because the client went away, that cancels everything spawned on the request's scope.
        let (context, request_end) = RequestContext::served(
            RequestId(self.shared.next_request.fetch_add(1, Ordering::Relaxed)),
            &self.shared.scopes,
            deadline,
            Some(self.peer),
            self.info.clone(),
        );
        Responding::Handling(Handling {
            handled: Contained::new(&*self.handler, Request::from_parts(parts, body), context),
            deadline: deadline.map(|deadline| self.timer.until(deadline)),
            request_end: Some(request_end),
            abort: self.abort.clone(),
            place: handling,
            // Held from the start, so that a request given up before its head still ends what is watched.
            unread: unread.map(Answering),
        })
    }
}

fn status_response(status: StatusCode, request: Option<RequestEnd>) -> Response<Guarded> {
    let mut response = Response::new(Guarded {
        body: Body::empty(),
        _request: request,
        _unread: None,
    });
    *response.status_mut() = status;
    response
}

struct Handling {
    handled: Contained,
    deadline: Option<super::timer::Sleep>,
    request_end: Option<RequestEnd>,
    abort: CancellationToken,
    /// The handler's place under `Config::max_handlers`.
    place: Option<Place>,
    unread: Option<Answering>,
}

impl Handling {
    /// Says what the response is, and has the request's body told when it is over.
    fn answer(&mut self, mut response: Response<Guarded>) -> Response<Guarded> {
        if let Some(answering) = self.unread.take() {
            let streaming = http_body::Body::size_hint(response.body())
                .exact()
                .is_none();
            if answering.0.answered(streaming) {
                response.headers_mut().insert(
                    header::CONNECTION,
                    header::HeaderValue::from_static("close"),
                );
            }
            response.body_mut()._unread = Some(answering);
        }
        response
    }
}

/// Held by a response body: dropping it says the response is over.
struct Answering(Arc<Unread<Incoming>>);

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.over();
    }
}

/// The response to one request: already decided, or waiting on the handler and the request's deadline. hyper keeps it
/// in a slot it allocates once a connection.
enum Responding {
    Refused(Option<Response<Guarded>>),
    Handling(Handling),
}

fn finish(
    response: Option<Response<Body>>,
    request_end: RequestEnd,
    abort: CancellationToken,
) -> Response<Guarded> {
    // The head has not been sent, so a handler that panicked can still be answered.
    let Some(response) = response else {
        return status_response(StatusCode::INTERNAL_SERVER_ERROR, Some(request_end));
    };
    let (parts, body) = response.into_parts();
    if http_body::Body::size_hint(&body).exact().is_some() {
        request_end.not_streaming();
    } else if !request_end.streaming() {
        // Its producer sees the consumer gone, and the request ends with what was spawned on it.
        return status_response(StatusCode::SERVICE_UNAVAILABLE, None);
    }
    if let Some(failed) = body.failure_signal() {
        // A producer that has already failed has put nothing on the wire, so the client can still be told. A failure
        // from here on can only end the response unfinished.
        if failed.is_cancelled() {
            return status_response(StatusCode::INTERNAL_SERVER_ERROR, Some(request_end));
        }
        // A producer that fails its body has a client that stopped reading; hyper is not polling the body and has no
        // write timeout, so the connection is dropped here.
        request_end.spawn(async move {
            failed.cancelled().await;
            abort.cancel();
        });
    }
    Response::from_parts(
        parts,
        Guarded {
            body,
            _request: Some(request_end),
            _unread: None,
        },
    )
}

impl Future for Responding {
    type Output = Result<Response<Guarded>, Infallible>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let handling = match self.get_mut() {
            Self::Refused(refused) => {
                return Poll::Ready(Ok(refused.take().expect("polled after completion")));
            }
            Self::Handling(handling) => handling,
        };
        if let Poll::Ready(response) = Pin::new(&mut handling.handled).poll(cx) {
            let request_end = handling
                .request_end
                .take()
                .expect("polled after completion");
            handling.place = None;
            let response = finish(response, request_end, handling.abort.clone());
            return Poll::Ready(Ok(handling.answer(response)));
        }
        if let Some(deadline) = &mut handling.deadline
            && Pin::new(deadline).poll(cx).is_ready()
        {
            let request_end = handling.request_end.take();
            handling.place = None;
            let response = status_response(StatusCode::SERVICE_UNAVAILABLE, request_end);
            return Poll::Ready(Ok(handling.answer(response)));
        }
        Poll::Pending
    }
}

/// A handler's future with its panics contained: one that panics, while being called or while being polled, ends with
/// `None` and is dropped, and nothing else is affected.
struct Contained(Option<BoxFuture<'static, Response<Body>>>);

impl Contained {
    fn new<H: Handler>(handler: &H, request: Request<Body>, context: RequestContext) -> Self {
        Self(catch_unwind(AssertUnwindSafe(|| handler.handle(request, context))).ok())
    }
}

impl Future for Contained {
    type Output = Option<Response<Body>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(future) = self.0.as_mut() else {
            return Poll::Ready(None);
        };
        match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(response)) => {
                self.0 = None;
                Poll::Ready(Some(response))
            }
            Err(_) => {
                self.0 = None;
                Poll::Ready(None)
            }
        }
    }
}

/// hyper's request body, as a turul body.
struct Wire {
    /// Taken only when the wire is dropped.
    incoming: Option<Incoming>,
    unread: Option<Arc<Unread<Incoming>>>,
}

impl http_body::Body for Wire {
    type Data = Bytes;
    type Error = BodyError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BodyError>>> {
        let this = &mut *self;
        let Some(incoming) = &mut this.incoming else {
            return Poll::Ready(None);
        };
        match &this.unread {
            Some(unread) => poll_read(incoming, unread, cx),
            None => Pin::new(incoming).poll_frame(cx),
        }
        .map_err(|error| BodyError::Source(Box::new(error)))
    }

    fn is_end_stream(&self) -> bool {
        self.incoming
            .as_ref()
            .is_none_or(http_body::Body::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.incoming
            .as_ref()
            .map_or_else(SizeHint::default, http_body::Body::size_hint)
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        if let Some(unread) = &self.unread
            && let Some(incoming) = self.incoming.take()
            && !http_body::Body::is_end_stream(&incoming)
        {
            unread.dropped(incoming);
        }
    }
}

/// A response body that keeps the request going until the body ends or is dropped.
struct Guarded {
    body: Body,
    _request: Option<RequestEnd>,
    _unread: Option<Answering>,
}

impl http_body::Body for Guarded {
    type Data = Bytes;
    type Error = BodyError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BodyError>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::task::Poll;
    use std::time::Duration;

    use turul_rt::Runtime;

    use super::{Config, ConnectionTimer, SocketState, Stall};

    /// Whether a refused write ends the wait within 300 ms under a limit of 50 ms.
    fn stalls(limit: Option<Duration>, handshaking: bool) -> bool {
        let runtime = Runtime::builder().build().expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(async {
            let socket = Arc::<SocketState>::default();
            socket.handshaking.store(handshaking, Ordering::Relaxed);
            socket.saw::<()>(&Poll::Pending);
            let timer = ConnectionTimer::new(handle.clone());
            let Some(mut stall) = Stall::new(limit, Some(socket), &timer) else {
                return false;
            };
            handle
                .clone()
                .timeout(Duration::from_millis(300), poll_fn(|cx| stall.poll(cx)))
                .await
                .is_ok()
        })
    }

    #[test]
    fn a_refused_write_stalls_unless_there_is_no_limit_or_a_handshake_is_under_way() {
        let limit = Some(Duration::from_millis(50));
        assert!(stalls(limit, false));
        assert!(!stalls(None, false));
        assert!(!stalls(limit, true));
    }

    #[test]
    fn a_server_is_bounded_by_default() {
        assert_eq!(Config::default().max_connections, Some(1024));
        // A handler may take as long as its work does: a server that wants a bound sets one.
        assert_eq!(Config::default().request_timeout, None);
    }
}
