//! The pooled client and the server's own limits, over loopback on each backend.

use std::future::poll_fn;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_io::{AsyncRead, AsyncWrite};
use http_body::Body as _;
use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::{
    Body, BodyError, Bytes, Connector, HeaderMap, HttpClient, HttpError, Listener, Request,
    RequestContext, Response, SendOptions, TcpConnector, Uri,
};
use turul_rt::net::{Net, TcpListener};
use turul_rt::{BoxFuture, CancellationToken, Runtime, RuntimeHandle};

/// Runs `check` on every backend.
fn run<F: std::future::Future>(check: impl Fn(RuntimeHandle) -> F) {
    for backend in ["native", "tokio"] {
        let runtime = Runtime::builder()
            .backend(backend)
            .worker_threads(2)
            .build()
            .expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(async {
            handle
                .clone()
                .timeout(Duration::from_secs(30), check(handle))
                .await
                .expect("finished within its limit");
        })
    }
}

async fn hello(_: Request<Body>, _: RequestContext) -> Response<Body> {
    Response::new(Body::from("hi"))
}

fn connector() -> TcpConnector<Net> {
    TcpConnector::new(Net::current().expect("inside a runtime"))
}

async fn start(config: Config) -> Server {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
    Server::builder()
        .listener(listener)
        .handler(hello)
        .config(config)
        .build()
        .unwrap()
}

fn get(server: &Server) -> Request<Body> {
    let uri: Uri = format!("http://{}/", server.local_addr()).parse().unwrap();
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

async fn fetch(client: &Client<TcpConnector<Net>>, server: &Server) {
    let response = client
        .send(get(server), SendOptions::default())
        .await
        .unwrap();
    assert_eq!(&response.into_body().collect(16).await.unwrap()[..], b"hi");
}

#[test]
fn a_connection_that_is_not_listening_is_a_connect_error() {
    run(|_| async move {
        let closed = start(Config::default()).await;
        let request = get(&closed);
        closed.shutdown(Duration::from_millis(100)).await;
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        let error = client
            .send(request, SendOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(error, HttpError::Connect(_)), "{error}");
    });
}

#[test]
fn a_request_without_an_authority_is_invalid() {
    run(|_| async move {
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        let request = Request::builder()
            .uri("/relative")
            .body(Body::empty())
            .unwrap();
        let error = client
            .send(request, SendOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(error, HttpError::InvalidRequest(_)), "{error}");
    });
}

#[test]
fn a_connection_goes_back_to_the_pool_once_the_body_is_read() {
    run(|_| async move {
        let server = start(Config::default()).await;
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        assert_eq!(client.idle_connections(), 0);
        fetch(&client, &server).await;
        assert_eq!(client.idle_connections(), 1);
        fetch(&client, &server).await;
        assert_eq!(client.idle_connections(), 1);
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn a_response_dropped_unread_does_not_return_its_connection() {
    run(|_| async move {
        let server = start(Config::default()).await;
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        let response = client
            .send(get(&server), SendOptions::default())
            .await
            .unwrap();
        drop(response);
        assert_eq!(client.idle_connections(), 0);
        fetch(&client, &server).await;
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn an_idle_connection_past_its_timeout_is_not_reused() {
    run(|handle| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let peer_port = |_: Request<Body>, cx: RequestContext| async move {
            Response::new(Body::from(
                cx.remote_addr.map_or(0, |addr| addr.port()).to_string(),
            ))
        };
        let server = Server::builder()
            .listener(listener)
            .handler(peer_port)
            .build()
            .unwrap();
        let config = ClientConfig {
            idle_timeout: Duration::from_millis(50),
            ..ClientConfig::default()
        };
        let client = Client::builder()
            .connector(connector())
            .config(config)
            .build()
            .expect("the runtime is named");
        let port = |response: Response<Body>| async move {
            response.into_body().collect(16).await.unwrap()
        };
        let first = port(
            client
                .send(get(&server), SendOptions::default())
                .await
                .unwrap(),
        )
        .await;
        let reused = port(
            client
                .send(get(&server), SendOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(first, reused, "a fresh idle connection is reused");
        handle
            .sleep_until(handle.now() + Duration::from_millis(150))
            .await;
        let after = port(
            client
                .send(get(&server), SendOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_ne!(
            first, after,
            "a connection idle past its timeout was reused"
        );
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn the_pool_keeps_at_most_the_configured_idle_connections_per_authority() {
    run(|handle| async move {
        let server = start(Config::default()).await;
        let config = ClientConfig {
            max_idle_per_authority: 2,
            ..ClientConfig::default()
        };
        let client = Arc::new(
            Client::builder()
                .connector(connector())
                .config(config)
                .build()
                .expect("the runtime is named"),
        );
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let client = Arc::clone(&client);
            let request = get(&server);
            tasks.push(handle.spawn(async move {
                let response = client.send(request, SendOptions::default()).await.unwrap();
                response.into_body().collect(16).await.unwrap();
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert!(
            client.idle_connections() <= 2,
            "{} idle",
            client.idle_connections()
        );
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn a_server_answers_each_request_with_a_distinct_id() {
    run(|_| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let echo_id = |_: Request<Body>, cx: RequestContext| async move {
            Response::new(Body::from(cx.request_id.to_string()))
        };
        let server = Server::builder()
            .listener(listener)
            .handler(echo_id)
            .build()
            .unwrap();
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        let mut seen = std::collections::HashSet::new();
        for _ in 0..5 {
            let response = client
                .send(get(&server), SendOptions::default())
                .await
                .unwrap();
            let id = response.into_body().collect(16).await.unwrap();
            assert!(seen.insert(id), "a request id repeated");
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn an_idle_connection_to_an_authority_not_visited_again_is_dropped() {
    run(|handle| async move {
        let first = start(Config::default()).await;
        let second = start(Config::default()).await;
        let config = ClientConfig {
            idle_timeout: Duration::from_millis(50),
            ..ClientConfig::default()
        };
        let client = Client::builder()
            .connector(connector())
            .config(config)
            .build()
            .expect("the runtime is named");
        fetch(&client, &first).await;
        assert_eq!(client.idle_connections(), 1);
        handle
            .sleep_until(handle.now() + Duration::from_millis(150))
            .await;
        fetch(&client, &second).await;
        assert_eq!(
            client.idle_connections(),
            1,
            "the connection to the first server stayed in the pool past its idle timeout"
        );
        first.shutdown(Duration::from_secs(1)).await;
        second.shutdown(Duration::from_secs(1)).await;
    });
}

/// A connector whose sockets belong to no runtime in particular leaves the builder to be told which to run on.
#[test]
fn a_client_that_nothing_names_a_runtime_for_is_refused() {
    struct Anywhere;
    impl Connector for Anywhere {
        type Io = turul_rt::net::TcpStream;

        fn connect(&self, _: &Uri) -> BoxFuture<'static, std::io::Result<Self::Io>> {
            Box::pin(async { Err(std::io::ErrorKind::Unsupported.into()) })
        }
    }
    let refused = Client::builder().connector(Anywhere).build();
    assert_eq!(
        refused.err().expect("refused").kind(),
        std::io::ErrorKind::InvalidInput
    );
}

/// A listener whose first accepts fail as a connection's own trouble does.
struct Faltering {
    inner: TcpListener,
    failures: AtomicUsize,
}

impl Listener for Faltering {
    type Io = turul_rt::net::TcpStream;

    fn accept(&self) -> BoxFuture<'_, std::io::Result<(Self::Io, SocketAddr)>> {
        Box::pin(async move {
            // One accept loop calls this, so the count cannot change between the two.
            if self.failures.load(Ordering::SeqCst) > 0 {
                self.failures.fetch_sub(1, Ordering::SeqCst);
                return Err(std::io::ErrorKind::ConnectionAborted.into());
            }
            Listener::accept(&self.inner).await
        })
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        Listener::runtime(&self.inner)
    }
}

#[test]
fn an_accept_that_fails_in_passing_is_tried_again() {
    run(|_| async move {
        let inner = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let listener = Faltering {
            inner,
            failures: AtomicUsize::new(2),
        };
        let server = Server::builder()
            .listener(listener)
            .handler(hello)
            .build()
            .unwrap();
        let client = Client::builder().connector(connector()).build().unwrap();
        fetch(&client, &server).await;
        server.shutdown(Duration::from_secs(1)).await;
    })
}

/// A POST that is cancelled or out of time before it is sent must not reach the server, even with a connection waiting
/// in the pool.
#[test]
fn a_send_already_cancelled_or_expired_sends_nothing() {
    run(|handle| async move {
        let posts = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let server = Server::builder()
            .listener(listener)
            .handler({
                let posts = Arc::clone(&posts);
                move |request: Request<Body>, _: RequestContext| {
                    if request.method() == "POST" {
                        posts.fetch_add(1, Ordering::SeqCst);
                    }
                    async { Response::new(Body::from("hi")) }
                }
            })
            .build()
            .unwrap();
        let client = Client::builder().connector(connector()).build().unwrap();
        let post = || {
            let mut request = get(&server);
            *request.method_mut() = "POST".parse().unwrap();
            request
        };
        for _ in 0..50 {
            fetch(&client, &server).await;
            let cancel = CancellationToken::new();
            cancel.cancel();
            let options = SendOptions {
                cancel: Some(cancel),
                ..SendOptions::default()
            };
            let sent = client.send(post(), options).await;
            assert!(matches!(sent, Err(HttpError::Cancelled)), "{sent:?}");

            fetch(&client, &server).await;
            let options = SendOptions {
                deadline: Some(handle.now()),
                ..SendOptions::default()
            };
            let sent = client.send(post(), options).await;
            assert!(matches!(sent, Err(HttpError::Timeout)), "{sent:?}");
        }
        handle
            .sleep_until(handle.now() + Duration::from_millis(100))
            .await;
        assert_eq!(posts.load(Ordering::SeqCst), 0);
        server.shutdown(Duration::from_secs(1)).await;
    })
}

/// The client's limit on a response head is at least 8 KiB, whatever the configured limit says.
#[test]
fn a_response_head_is_read_up_to_the_clients_floor() {
    run(|_| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let server = Server::builder()
            .listener(listener)
            .handler(|request: Request<Body>, _: RequestContext| {
                let size = if request.uri().path() == "/large" {
                    32 * 1024
                } else {
                    4 * 1024
                };
                async move {
                    Response::builder()
                        .header("x-padding", "p".repeat(size))
                        .body(Body::empty())
                        .unwrap()
                }
            })
            .build()
            .unwrap();
        let mut config = ClientConfig::default();
        config.limits.max_header_bytes = 1024;
        let client = Client::builder()
            .connector(connector())
            .config(config)
            .build()
            .unwrap();
        let response = client
            .send(get(&server), SendOptions::default())
            .await
            .expect("a head under the floor is read");
        assert_eq!(response.headers()["x-padding"].len(), 4 * 1024);
        let mut large = get(&server);
        *large.uri_mut() = format!("http://{}/large", server.local_addr())
            .parse()
            .unwrap();
        let sent = client.send(large, SendOptions::default()).await;
        assert!(matches!(sent, Err(HttpError::Protocol(_))), "{sent:?}");
        server.shutdown(Duration::from_secs(1)).await;
    })
}

/// A shutdown while the accept loop waits to try again still finishes.
#[test]
fn shutdown_finishes_while_an_accept_is_waiting_to_be_tried_again() {
    run(|handle| async move {
        let inner = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let listener = Faltering {
            inner,
            failures: AtomicUsize::new(usize::MAX),
        };
        let server = Server::builder()
            .listener(listener)
            .handler(hello)
            .build()
            .unwrap();
        handle
            .sleep_until(handle.now() + Duration::from_millis(20))
            .await;
        handle
            .clone()
            .timeout(Duration::from_secs(1), server.shutdown(Duration::ZERO))
            .await
            .expect("shutdown finishes");
    })
}

/// A connection whose reads can be made to fail without waking whoever waits for them: the failure is found only when
/// something else wakes the connection's task, which in the test below is the request it is handed.
struct Severable {
    inner: turul_rt::net::TcpStream,
    severed: Arc<AtomicBool>,
}

impl AsyncRead for Severable {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.severed.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Severable {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_close(cx)
    }
}

/// Plain TCP, keeping the switch of every connection made.
#[derive(Clone)]
struct Severing {
    made: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
    /// Set, a new connection never completes.
    stall: Arc<AtomicBool>,
}

impl Connector for Severing {
    type Io = Severable;

    fn connect(&self, uri: &Uri) -> BoxFuture<'static, std::io::Result<Severable>> {
        let connecting = Connector::connect(&connector(), uri);
        let made = Arc::clone(&self.made);
        let stall = self.stall.load(Ordering::SeqCst);
        Box::pin(async move {
            let severed = Arc::new(AtomicBool::new(false));
            made.lock().unwrap().push(Arc::clone(&severed));
            if stall {
                std::future::pending::<()>().await;
            }
            Ok(Severable {
                inner: connecting.await?,
                severed,
            })
        })
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        Connector::runtime(&connector())
    }
}

/// A pooled connection that turns out dead hands the request back unsent, and the client sends it once on another. One
/// thread runs everything, so the connection's task is parked when its socket is severed.
#[test]
fn a_request_a_dead_pooled_connection_hands_back_is_sent_once() {
    for backend in ["native", "tokio"] {
        let runtime = Runtime::builder()
            .backend(backend)
            .current_thread()
            .build()
            .expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(async {
            let requests = Arc::new(AtomicUsize::new(0));
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
            let server = Server::builder()
                .listener(listener)
                .handler({
                    let requests = Arc::clone(&requests);
                    move |_: Request<Body>, _: RequestContext| {
                        requests.fetch_add(1, Ordering::SeqCst);
                        async { Response::new(Body::from("hi")) }
                    }
                })
                .build()
                .unwrap();
            let severing = Severing {
                made: Arc::default(),
                stall: Arc::default(),
            };
            let client = Client::builder()
                .connector(severing.clone())
                .build()
                .unwrap();
            let post = || {
                let mut request = get(&server);
                *request.method_mut() = "POST".parse().unwrap();
                request
            };
            let send = async |request| {
                let response = client.send(request, SendOptions::default()).await?;
                Ok::<_, HttpError>(response.into_body().collect(16).await.unwrap())
            };

            send(post()).await.unwrap();
            handle
                .sleep_until(handle.now() + Duration::from_millis(20))
                .await;
            assert_eq!(client.idle_connections(), 1);
            severing.made.lock().unwrap()[0].store(true, Ordering::SeqCst);

            let answered = handle
                .clone()
                .timeout(Duration::from_secs(10), send(post()))
                .await
                .expect("finished within its limit");
            assert_eq!(&answered.expect("sent on another connection")[..], b"hi");
            assert_eq!(requests.load(Ordering::SeqCst), 2);
            assert_eq!(severing.made.lock().unwrap().len(), 2);
            server.shutdown(Duration::from_secs(1)).await;
        });
    }
}

/// Every stale connection in the pool hands the request back in turn, and it reaches the server once.
#[test]
fn a_request_passes_over_every_dead_pooled_connection_and_arrives_once() {
    const STALE: usize = 3;
    for backend in ["native", "tokio"] {
        let runtime = Runtime::builder()
            .backend(backend)
            .current_thread()
            .build()
            .expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(async {
            let requests = Arc::new(AtomicUsize::new(0));
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
            let server = Server::builder()
                .listener(listener)
                .handler({
                    let requests = Arc::clone(&requests);
                    let handle = handle.clone();
                    move |_: Request<Body>, _: RequestContext| {
                        requests.fetch_add(1, Ordering::SeqCst);
                        let (requests, handle) = (Arc::clone(&requests), handle.clone());
                        // Held until as many requests are in flight as connections are wanted.
                        async move {
                            while requests.load(Ordering::SeqCst) < STALE {
                                handle
                                    .sleep_until(handle.now() + Duration::from_millis(1))
                                    .await;
                            }
                            Response::new(Body::from("hi"))
                        }
                    }
                })
                .build()
                .unwrap();
            let severing = Severing {
                made: Arc::default(),
                stall: Arc::default(),
            };
            let client = Client::builder()
                .connector(severing.clone())
                .build()
                .unwrap();

            let first: Vec<_> = (0..STALE)
                .map(|_| {
                    let sending = client.send(get(&server), SendOptions::default());
                    handle.spawn(async move {
                        sending
                            .await
                            .unwrap()
                            .into_body()
                            .collect(16)
                            .await
                            .unwrap()
                    })
                })
                .collect();
            for sent in first {
                sent.await.unwrap();
            }
            handle
                .sleep_until(handle.now() + Duration::from_millis(20))
                .await;
            assert_eq!(client.idle_connections(), STALE);
            for severed in severing.made.lock().unwrap().iter() {
                severed.store(true, Ordering::SeqCst);
            }

            let mut request = get(&server);
            *request.method_mut() = "POST".parse().unwrap();
            let response = client
                .send(request, SendOptions::default())
                .await
                .expect("sent on a new connection");
            assert_eq!(&response.into_body().collect(16).await.unwrap()[..], b"hi");
            assert_eq!(requests.load(Ordering::SeqCst), STALE + 1);
            assert_eq!(severing.made.lock().unwrap().len(), STALE + 1);
            server.shutdown(Duration::from_secs(1)).await;
        });
    }
}

/// A deadline or a token that ends a send while it waits for another connection ends it there, and nothing is sent.
#[test]
fn a_deadline_or_cancel_ends_a_retry_and_nothing_is_replayed() {
    for backend in ["native", "tokio"] {
        for cancel in [false, true] {
            let runtime = Runtime::builder()
                .backend(backend)
                .current_thread()
                .build()
                .expect("runtime builds");
            let handle = runtime.handle();
            runtime.block_on(async {
                let requests = Arc::new(AtomicUsize::new(0));
                let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
                let server = Server::builder()
                    .listener(listener)
                    .handler({
                        let requests = Arc::clone(&requests);
                        move |_: Request<Body>, _: RequestContext| {
                            requests.fetch_add(1, Ordering::SeqCst);
                            async { Response::new(Body::from("hi")) }
                        }
                    })
                    .build()
                    .unwrap();
                let severing = Severing {
                    made: Arc::default(),
                    stall: Arc::default(),
                };
                let client = Client::builder()
                    .connector(severing.clone())
                    .build()
                    .unwrap();
                let first = client.send(get(&server), SendOptions::default()).await;
                first.unwrap().into_body().collect(16).await.unwrap();
                handle
                    .sleep_until(handle.now() + Duration::from_millis(20))
                    .await;
                severing.made.lock().unwrap()[0].store(true, Ordering::SeqCst);
                severing.stall.store(true, Ordering::SeqCst);

                let token = CancellationToken::new();
                let later = handle.now() + Duration::from_millis(100);
                let mut options = SendOptions::default();
                if cancel {
                    options.cancel = Some(token.clone());
                    let timer = handle.clone();
                    handle.spawn(async move {
                        timer.sleep_until(later).await;
                        token.cancel();
                    });
                } else {
                    options.deadline = Some(later);
                }
                let mut request = get(&server);
                *request.method_mut() = "POST".parse().unwrap();
                let error = client.send(request, options).await.unwrap_err();
                if cancel {
                    assert!(matches!(error, HttpError::Cancelled), "{error}");
                } else {
                    assert!(matches!(error, HttpError::Timeout), "{error}");
                }
                assert_eq!(severing.made.lock().unwrap().len(), 2);
                assert_eq!(requests.load(Ordering::SeqCst), 1);
                server.shutdown(Duration::from_secs(1)).await;
            });
        }
    }
}

/// A connection that closes before the body it announced is over fails the body with the source's error.
#[test]
fn a_response_cut_short_fails_the_body_with_its_source() {
    run(|handle| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let uri: Uri = format!("http://{}/", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let served = handle.spawn(async move {
            let (mut io, _) = Listener::accept(&listener).await.unwrap();
            let mut head = Vec::new();
            let mut read = [0; 512];
            while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                let count = poll_fn(|cx| Pin::new(&mut io).poll_read(cx, &mut read))
                    .await
                    .unwrap();
                head.extend_from_slice(&read[..count]);
            }
            let mut answer: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc";
            while !answer.is_empty() {
                let count = poll_fn(|cx| Pin::new(&mut io).poll_write(cx, answer))
                    .await
                    .unwrap();
                answer = &answer[count..];
            }
        });
        let client = Client::builder().connector(connector()).build().unwrap();
        let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
        let response = client.send(request, SendOptions::default()).await.unwrap();
        served.await.unwrap();
        let error = response.into_body().collect(16).await.unwrap_err();
        assert!(matches!(error, BodyError::Source(_)), "{error}");
    });
}

/// HTTP/1.1 carries trailers only to a client that asked for them, for fields the head declares.
#[test]
fn trailers_cross_a_connection() {
    run(|_| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let server = Server::builder()
            .listener(listener)
            .handler(|_: Request<Body>, cx: RequestContext| async move {
                let (sender, body) = Body::channel(2, 64);
                cx.spawn(async move {
                    sender.send(Bytes::from_static(b"data")).await.unwrap();
                    let mut trailers = HeaderMap::new();
                    trailers.insert("x-done", "yes".parse().unwrap());
                    sender.send_trailers(trailers).await.unwrap();
                });
                let mut response = Response::new(body);
                response
                    .headers_mut()
                    .insert("trailer", "x-done".parse().unwrap());
                response
            })
            .build()
            .unwrap();
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        let mut request = get(&server);
        request
            .headers_mut()
            .insert("te", "trailers".parse().unwrap());
        let response = client.send(request, SendOptions::default()).await.unwrap();
        let mut body = response.into_body();
        let (mut data, mut trailers) = (Vec::new(), None);
        while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
            match frame.unwrap().into_data() {
                Ok(bytes) => data.extend_from_slice(&bytes),
                Err(frame) => trailers = frame.into_trailers().ok(),
            }
        }
        assert_eq!(data, b"data");
        assert_eq!(trailers.expect("trailers arrived")["x-done"], "yes");
        server.shutdown(Duration::from_millis(100)).await;
    });
}

#[test]
fn a_host_name_is_resolved() {
    run(|_| async move {
        let server = start(Config::default()).await;
        let uri: Uri = format!("http://localhost:{}/", server.local_addr().port())
            .parse()
            .unwrap();
        let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
        let client = Client::builder()
            .connector(connector())
            .build()
            .expect("the runtime is named");
        let response = client.send(request, SendOptions::default()).await.unwrap();
        assert_eq!(&response.into_body().collect(16).await.unwrap()[..], b"hi");
        server.shutdown(Duration::from_millis(100)).await;
    });
}
