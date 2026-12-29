use std::future::{Future, poll_fn};
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{CONNECTION, HOST};
use http::uri::PathAndQuery;
use http::{HeaderValue, Request, Response, Uri};
use http_body::{Body as _, Frame, SizeHint};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use turul_rt_core::{BoxFuture, CancellationToken, RuntimeHandle};

use super::bridge::Io;
use super::race::{Either, race};
use crate::io::{authority, runtime_for};
use crate::places::{Full, Keyed, KeyedPlace};
use crate::pool::Pool;
use crate::{Body, BodyError, Connector, HttpClient, HttpError, Limits, SendOptions};

/// How a client keeps its connections.
#[derive(Debug, Clone, Copy)]
pub struct ClientConfig {
    pub limits: Limits,
    /// Idle connections kept per scheme, host and port.
    pub max_idle_per_authority: usize,
    /// How long an idle connection may wait to be reused.
    pub idle_timeout: Duration,
    /// The most connections to one scheme, host and port, counting those connecting, in use and idle. A send that
    /// would need one more fails at once with [`HttpError::Saturated`]. `None`, the default, leaves it unbounded.
    pub max_connections_per_authority: Option<usize>,
    /// The most connections to every authority together. At it, a send closes the connection idle longest and takes
    /// its place, and fails with [`HttpError::Saturated`] when none is idle. `None`, the default, leaves it unbounded.
    pub max_connections: Option<usize>,
    /// The longest a connect may take, TLS included, apart from the request's own deadline. `None`, the default,
    /// leaves it to the deadline.
    pub connect_timeout: Option<Duration>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            max_idle_per_authority: 8,
            idle_timeout: Duration::from_secs(30),
            max_connections_per_authority: None,
            max_connections: None,
            connect_timeout: None,
        }
    }
}

type Key = (String, String, u16);

/// An HTTP/1.1 client with a connection pool. A connection goes back to the pool only when its response body has
/// been read to the end; a request dropped before then closes its connection.
pub struct Client<C> {
    inner: Arc<Inner<C>>,
}

struct Inner<C> {
    connector: C,
    runtime: RuntimeHandle,
    config: ClientConfig,
    pool: Pool<Key, Idle>,
    /// Counted only when there is a limit to hold them to.
    counts: Option<Arc<Keyed<Key>>>,
}

/// A connection that is in use. Dropping it with its sender still inside closes the connection.
struct Live {
    sender: Option<SendRequest<Body>>,
    kill: CancellationToken,
    /// The connection's place under the client's limits, held for as long as the client holds the connection.
    place: Option<KeyedPlace<Key>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        if self.sender.is_some() {
            self.kill.cancel();
        }
    }
}

struct Idle {
    live: Live,
    since: Instant,
}

/// What a [`Client`] is made from. It needs a connector; the settings default to [`ClientConfig::default`], and the
/// runtime to the one the connector's sockets belong to.
#[must_use]
pub struct ClientBuilder<C = ()> {
    connector: C,
    config: ClientConfig,
    runtime: Option<RuntimeHandle>,
}

impl<C> ClientBuilder<C> {
    pub fn connector<T: Connector>(self, connector: T) -> ClientBuilder<T> {
        ClientBuilder {
            connector,
            config: self.config,
            runtime: self.runtime,
        }
    }

    pub fn config(mut self, config: ClientConfig) -> Self {
        self.config = config;
        self
    }

    /// The runtime the client's connections are driven on. A connector that belongs to another one is refused.
    pub fn runtime(mut self, runtime: &RuntimeHandle) -> Self {
        self.runtime = Some(runtime.clone());
        self
    }
}

impl<C: Connector> ClientBuilder<C> {
    /// Makes the client. It fails when which runtime to run on is not settled.
    pub fn build(self) -> io::Result<Client<C>> {
        if self.config.connect_timeout == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a connect timeout of no time would refuse everything; `None` is no timeout",
            ));
        }
        let runtime = runtime_for(self.runtime, self.connector.runtime())?;
        let config = self.config;
        let counts = (config.max_connections.is_some()
            || config.max_connections_per_authority.is_some())
        .then(|| Keyed::new(config.max_connections, config.max_connections_per_authority));
        Ok(Client {
            inner: Arc::new(Inner {
                connector: self.connector,
                runtime,
                config: self.config,
                pool: Pool::new(),
                counts,
            }),
        })
    }
}

impl Client<()> {
    pub fn builder() -> ClientBuilder {
        ClientBuilder {
            connector: (),
            config: ClientConfig::default(),
            runtime: None,
        }
    }
}

impl<C: Connector> Client<C> {
    /// Idle connections held now, across authorities. One found closed or past its timeout is counted until the pool
    /// drops it.
    pub fn idle_connections(&self) -> usize {
        self.inner.pool.len()
    }
}

impl<C: Connector> HttpClient for Client<C> {
    fn send(
        &self,
        request: Request<Body>,
        options: SendOptions,
    ) -> BoxFuture<'static, Result<Response<Body>, HttpError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            // A runtime's timer need not be ready on its first poll, so a deadline already passed is seen here.
            if options
                .deadline
                .is_some_and(|deadline| deadline <= inner.runtime.now())
            {
                return Err(HttpError::Timeout);
            }
            let mut deadline = options
                .deadline
                .map(|deadline| inner.runtime.sleep_until(deadline));
            let mut cancelled = options
                .cancel
                .map(|token| Box::pin(async move { token.cancelled().await }));
            let limit = poll_fn(|cx| {
                if let Some(cancelled) = &mut cancelled
                    && cancelled.as_mut().poll(cx).is_ready()
                {
                    return Poll::Ready(HttpError::Cancelled);
                }
                if let Some(deadline) = &mut deadline
                    && Pin::new(deadline).poll(cx).is_ready()
                {
                    return Poll::Ready(HttpError::Timeout);
                }
                Poll::Pending
            });
            // The limit is looked at first: a send that is already cancelled never reaches a connection.
            match race(limit, Arc::clone(&inner).exchange(request)).await {
                Either::First(error) => Err(error),
                Either::Second(result) => result,
            }
        })
    }
}

fn key_of(uri: &Uri, connector: &impl Connector) -> Result<Key, HttpError> {
    let scheme = uri.scheme_str().unwrap_or("http");
    if !connector.supports(scheme) {
        return Err(HttpError::InvalidRequest(
            "the connector does not connect for this scheme",
        ));
    }
    let (host, port) = authority(uri).ok_or(HttpError::InvalidRequest("the uri has no host"))?;
    Ok((scheme.to_owned(), host.to_owned(), port))
}

impl<C: Connector> Inner<C> {
    async fn exchange(
        self: Arc<Self>,
        request: Request<Body>,
    ) -> Result<Response<Body>, HttpError> {
        let (mut parts, body) = request.into_parts();
        let key = key_of(&parts.uri, &self.connector)?;
        let origin = parts.uri.clone();
        if !parts.headers.contains_key(HOST)
            && let Some(host) = origin.host()
            && let Ok(value) = HeaderValue::from_str(&match origin.port_u16() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        {
            parts.headers.insert(HOST, value);
        }
        parts.uri = Uri::from(
            origin
                .path_and_query()
                .cloned()
                .unwrap_or_else(|| PathAndQuery::from_static("/")),
        );
        let mut request = Request::from_parts(parts, body);
        loop {
            let (mut live, reused) = match self.checkout(&key).await {
                Some(live) => (live, true),
                None => {
                    let place = self.place(&key)?;
                    let mut live = self.connect(&origin).await?;
                    live.place = place;
                    (live, false)
                }
            };
            let sender = live
                .sender
                .as_mut()
                .expect("a live connection holds its sender");
            match sender.try_send_request(request).await {
                Ok(response) => return Ok(self.finish(key, live, response)),
                Err(mut error) => {
                    // A pooled connection the server closed fails without taking the request, which is then safe to
                    // send on a fresh one. Any other failure may have reached the server, so it is reported.
                    let message = error.take_message();
                    match message {
                        Some(unsent) if reused => request = unsent,
                        _ => return Err(HttpError::Protocol(Box::new(error.into_error()))),
                    }
                }
            }
        }
    }

    async fn checkout(&self, key: &Key) -> Option<Live> {
        loop {
            let Idle { mut live, since } = self.pool.take(key)?;
            if since + self.config.idle_timeout < self.runtime.now() {
                continue;
            }
            let Some(sender) = live.sender.as_mut() else {
                continue;
            };
            if sender.is_closed() || sender.ready().await.is_err() {
                continue;
            }
            return Some(live);
        }
    }

    /// A place for one more connection to `key`, where the client counts them. At the limit for all authorities, the
    /// connection idle longest is closed and its place taken.
    fn place(&self, key: &Key) -> Result<Option<KeyedPlace<Key>>, HttpError> {
        let Some(counts) = &self.counts else {
            return Ok(None);
        };
        match Keyed::take(counts, key) {
            Ok(place) => Ok(Some(place)),
            Err(Full::Key) => Err(HttpError::Saturated),
            Err(Full::Total) => {
                let mut oldest = self
                    .pool
                    .take_oldest(|idle| idle.since)
                    .ok_or(HttpError::Saturated)?;
                let place = oldest
                    .live
                    .place
                    .take()
                    .and_then(|place| place.hand_to(key));
                place.map(Some).ok_or(HttpError::Saturated)
            }
        }
    }

    async fn connect(&self, uri: &Uri) -> Result<Live, HttpError> {
        let connecting = self.connector.connect(uri);
        let io = match self.config.connect_timeout {
            Some(limit) => match race(
                connecting,
                self.runtime.sleep_until(self.runtime.now() + limit),
            )
            .await
            {
                Either::First(connected) => connected,
                Either::Second(_) => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the connect timeout passed",
                )),
            },
            None => connecting.await,
        }
        .map_err(HttpError::Connect)?;
        let limits = self.config.limits;
        let (sender, connection) = http1::Builder::new()
            .max_headers(limits.max_headers)
            .max_buf_size(limits.max_header_bytes.max(8192))
            .handshake::<_, Body>(Io::new(io))
            .await
            .map_err(|error| HttpError::Protocol(Box::new(error)))?;
        let kill = CancellationToken::new();
        let stop = kill.clone();
        self.runtime.spawn(async move {
            let _ = race(stop.cancelled(), connection).await;
        });
        Ok(Live {
            sender: Some(sender),
            kill,
            place: None,
        })
    }

    fn finish(
        self: &Arc<Self>,
        key: Key,
        live: Live,
        response: Response<Incoming>,
    ) -> Response<Body> {
        let (parts, incoming) = response.into_parts();
        let closing = parts
            .headers
            .get(CONNECTION)
            .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"close"));
        let returning = Returning {
            incoming,
            held: Some((live, key, Arc::clone(self))),
            reusable: !closing,
        };
        let mut returning = returning;
        if returning.incoming.is_end_stream() {
            returning.release();
            return Response::from_parts(parts, Body::empty());
        }
        Response::from_parts(parts, Body::wrap(returning))
    }

    fn release(&self, key: Key, live: Live) {
        let now = self.runtime.now();
        let idle = Idle { live, since: now };
        // What is closed or past its idle timeout goes with every release.
        self.pool
            .put(key, idle, self.config.max_idle_per_authority, |idle| {
                idle.since + self.config.idle_timeout >= now
                    && idle
                        .live
                        .sender
                        .as_ref()
                        .is_some_and(|sender| !sender.is_closed())
            });
    }
}

/// A response body that hands its connection back to the pool when it ends.
struct Returning<C: Connector> {
    incoming: Incoming,
    held: Option<(Live, Key, Arc<Inner<C>>)>,
    /// Whether the connection goes back to the pool when the body ends. A response that said `Connection: close`
    /// holds its connection until then and lets it go, closed, once the whole body has been read.
    reusable: bool,
}

impl<C: Connector> Returning<C> {
    fn release(&mut self) {
        // A connection that is not reusable is dropped here, closed, now that its body is over.
        if let Some((live, key, inner)) = self.held.take()
            && self.reusable
        {
            inner.release(key, live);
        }
    }
}

impl<C: Connector> http_body::Body for Returning<C> {
    type Data = Bytes;
    type Error = BodyError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BodyError>>> {
        let polled = Pin::new(&mut self.incoming).poll_frame(cx);
        match polled {
            Poll::Ready(None) => {
                self.release();
                Poll::Ready(None)
            }
            Poll::Ready(Some(Ok(frame))) => {
                if self.incoming.is_end_stream() {
                    self.release();
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(error))) => {
                Poll::Ready(Some(Err(BodyError::Source(Box::new(error)))))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.incoming.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.incoming.size_hint()
    }
}
