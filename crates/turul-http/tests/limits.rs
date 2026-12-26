//! The limits a server and a client can be given: what is refused at each, and when a place is given back.

use std::future::pending;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::{
    Body, BodyError, Connector, HttpClient, HttpError, Request, RequestContext, Response,
    SendOptions, StatusCode, TcpConnector, Uri,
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

/// What the handler has done, and what lets its waiting requests finish.
#[derive(Default)]
struct Seen {
    started: AtomicUsize,
    refused: AtomicUsize,
    release: CancellationToken,
    /// A request's context, kept past the request.
    kept: Mutex<Option<RequestContext>>,
}

/// `/wait` answers once released, `/stream` reserves and streams until released, `/unasked` streams without asking,
/// `/whole` reserves and answers whole, and anything else answers at once.
async fn paths(seen: Arc<Seen>, request: Request<Body>, cx: RequestContext) -> Response<Body> {
    let path = request.uri().path();
    if matches!(path, "/stream" | "/whole") && cx.reserve_stream().is_err() {
        seen.refused.fetch_add(1, Ordering::SeqCst);
        let mut refused = Response::new(Body::from("full"));
        *refused.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        return refused;
    }
    seen.started.fetch_add(1, Ordering::SeqCst);
    match path {
        "/wait" => {
            seen.release.cancelled().await;
            Response::new(Body::from("released"))
        }
        "/stream" | "/unasked" => {
            let (sender, body) = Body::channel(2, 1024);
            let release = seen.release.clone();
            cx.spawn(async move {
                let _ = sender.send(Bytes::from_static(b"first")).await;
                release.cancelled().await;
            });
            Response::new(body)
        }
        "/hang" => pending().await,
        "/panic" => panic!("handler failed on purpose"),
        "/panic-reserved" => {
            if cx.reserve_stream().is_err() {
                let mut full = Response::new(Body::from("full"));
                *full.status_mut() = StatusCode::TOO_MANY_REQUESTS;
                return full;
            }
            panic!("handler failed on purpose")
        }
        "/keep" => {
            cx.reserve_stream().expect("a place");
            *seen.kept.lock().unwrap() = Some(cx);
            Response::new(Body::from("kept"))
        }
        "/fail" => {
            let (sender, body) = Body::channel(2, 1024);
            cx.spawn(async move {
                let _ = sender.send(Bytes::from_static(b"first")).await;
                sender.fail(BodyError::Disconnected);
            });
            Response::new(body)
        }
        _ => Response::new(Body::from("done")),
    }
}

async fn serve(seen: &Arc<Seen>, config: Config) -> Server {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
    Server::builder()
        .listener(listener)
        .handler({
            let seen = Arc::clone(seen);
            move |request, cx| paths(Arc::clone(&seen), request, cx)
        })
        .config(config)
        .build()
        .unwrap()
}

fn client(config: ClientConfig) -> Arc<Client<TcpConnector<Net>>> {
    let net = Net::current().expect("inside a runtime");
    Arc::new(
        Client::builder()
            .connector(TcpConnector::new(net))
            .config(config)
            .build()
            .unwrap(),
    )
}

async fn get<C: Connector>(
    client: &Client<C>,
    server: &Server,
    path: &str,
) -> Result<Response<Body>, HttpError> {
    let mut request = Request::new(Body::empty());
    *request.uri_mut() = format!("http://{}{path}", server.local_addr())
        .parse()
        .unwrap();
    client.send(request, SendOptions::default()).await
}

async fn until(handle: &RuntimeHandle, what: impl Fn() -> bool) {
    while !what() {
        handle
            .sleep_until(handle.now() + Duration::from_millis(5))
            .await;
    }
}

/// Over the limit the answer is `503` and the handler is not called; the place comes back with the response head, and
/// with a request given up.
#[test]
fn handlers_are_limited_and_their_places_come_back() {
    run(|handle| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(
            &seen,
            Config {
                max_handlers: Some(1),
                request_timeout: Some(Duration::from_millis(500)),
                ..Config::default()
            },
        )
        .await;
        let client = client(ClientConfig::default());

        // A handler that never answers gives its place back when its request is given up.
        let hung = get(&*client, &server, "/hang").await.unwrap();
        assert_eq!(hung.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(seen.started.load(Ordering::SeqCst), 1);

        let waiting = {
            let (client, address) = (Arc::clone(&client), server.local_addr());
            handle.spawn(async move {
                let mut request = Request::new(Body::empty());
                *request.uri_mut() = format!("http://{address}/wait").parse().unwrap();
                client.send(request, SendOptions::default()).await
            })
        };
        until(&handle, || seen.started.load(Ordering::SeqCst) == 2).await;
        let refused = get(&*client, &server, "/").await.unwrap();
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(seen.started.load(Ordering::SeqCst), 2);

        seen.release.cancel();
        assert_eq!(waiting.await.unwrap().unwrap().status(), StatusCode::OK);
        assert_eq!(
            get(&*client, &server, "/").await.unwrap().status(),
            StatusCode::OK
        );
        server.shutdown(Duration::from_secs(1)).await;
    });
}

/// A handler that asks first is refused before it acts; one that does not is answered `503`. A whole body takes no
/// place, and a stream gives its place back when its client leaves.
#[test]
fn streaming_responses_are_limited_and_their_places_come_back() {
    run(|handle| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(
            &seen,
            Config {
                max_streams: Some(1),
                ..Config::default()
            },
        )
        .await;
        let client = client(ClientConfig::default());

        // Reserving for a whole answer keeps nothing.
        for _ in 0..3 {
            let whole = get(&*client, &server, "/whole").await.unwrap();
            assert_eq!(whole.status(), StatusCode::OK);
        }

        let held = get(&*client, &server, "/stream").await.unwrap();
        assert_eq!(held.status(), StatusCode::OK);
        let asked = get(&*client, &server, "/stream").await.unwrap();
        assert_eq!(asked.status(), StatusCode::TOO_MANY_REQUESTS);
        let unasked = get(&*client, &server, "/unasked").await.unwrap();
        assert_eq!(unasked.status(), StatusCode::SERVICE_UNAVAILABLE);
        let short = get(&*client, &server, "/").await.unwrap();
        assert_eq!(short.status(), StatusCode::OK);

        drop(held);
        loop {
            let again = get(&*client, &server, "/stream").await.unwrap();
            if again.status() == StatusCode::OK {
                break;
            }
            handle
                .sleep_until(handle.now() + Duration::from_millis(5))
                .await;
        }
        server.shutdown(Duration::from_millis(100)).await;
    });
}

/// At an authority's limit a send fails at once, and succeeds once a connection is free.
#[test]
fn a_client_holds_no_more_connections_than_its_limit_for_an_authority() {
    run(|_| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(&seen, Config::default()).await;
        let client = client(ClientConfig {
            max_connections_per_authority: Some(1),
            ..ClientConfig::default()
        });
        let held = get(&*client, &server, "/stream").await.unwrap();
        assert!(matches!(
            get(&*client, &server, "/").await,
            Err(HttpError::Saturated)
        ));
        drop(held);
        let free = get(&*client, &server, "/").await.unwrap();
        assert_eq!(free.status(), StatusCode::OK);
        seen.release.cancel();
        server.shutdown(Duration::from_millis(100)).await;
    });
}

/// At the limit for all authorities, an idle connection to one makes way for a connection to another.
#[test]
fn a_client_closes_an_idle_connection_to_make_way() {
    run(|_| async move {
        let seen = Arc::new(Seen::default());
        let first = serve(&seen, Config::default()).await;
        let second = serve(&seen, Config::default()).await;
        let client = client(ClientConfig {
            max_connections: Some(1),
            ..ClientConfig::default()
        });
        for server in [&first, &second, &first] {
            let response = get(&*client, server, "/").await.unwrap();
            response.into_body().collect(64).await.unwrap();
            assert_eq!(client.idle_connections(), 1);
        }
        let held = get(&*client, &first, "/stream").await.unwrap();
        assert!(matches!(
            get(&*client, &second, "/").await,
            Err(HttpError::Saturated)
        ));
        drop(held);
        seen.release.cancel();
        first.shutdown(Duration::from_millis(100)).await;
        second.shutdown(Duration::from_millis(100)).await;
    });
}

/// A timeout of no time is a mistake in the configuration, and refused as one.
#[test]
fn a_timeout_of_no_time_is_refused() {
    run(|_| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let built = Server::builder()
            .listener(listener)
            .handler(|request, cx| paths(Arc::default(), request, cx))
            .config(Config {
                write_timeout: Some(Duration::ZERO),
                ..Config::default()
            })
            .build();
        assert!(built.is_err());
        let net = Net::current().expect("inside a runtime");
        let built = Client::builder()
            .connector(TcpConnector::new(net))
            .config(ClientConfig {
                connect_timeout: Some(Duration::ZERO),
                ..ClientConfig::default()
            })
            .build();
        assert!(built.is_err());
    });
}

/// A connector whose first connect never completes, and whose later ones do.
struct Stuck {
    net: TcpConnector<Net>,
    stuck: AtomicBool,
}

impl Connector for Stuck {
    type Io = <TcpConnector<Net> as Connector>::Io;

    fn connect(&self, uri: &Uri) -> BoxFuture<'static, std::io::Result<Self::Io>> {
        if self.stuck.swap(false, Ordering::SeqCst) {
            Box::pin(pending())
        } else {
            self.net.connect(uri)
        }
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        self.net.runtime()
    }
}

/// A connect that never completes ends at the connect timeout, or with its send's deadline, and leaves its place free.
#[test]
fn a_connect_that_never_completes_gives_its_place_back() {
    run(|handle| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(&seen, Config::default()).await;
        for timeout in [Some(Duration::from_millis(100)), None] {
            let client = Client::builder()
                .connector(Stuck {
                    net: TcpConnector::new(Net::current().expect("inside a runtime")),
                    stuck: AtomicBool::new(true),
                })
                .config(ClientConfig {
                    max_connections_per_authority: Some(1),
                    connect_timeout: timeout,
                    ..ClientConfig::default()
                })
                .build()
                .unwrap();
            let mut request = Request::new(Body::empty());
            *request.uri_mut() = format!("http://{}/", server.local_addr()).parse().unwrap();
            let options = SendOptions {
                deadline: timeout
                    .is_none()
                    .then(|| handle.now() + Duration::from_millis(100)),
                cancel: None,
            };
            match client.send(request, options).await {
                Err(HttpError::Connect(error)) if timeout.is_some() => {
                    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut)
                }
                Err(HttpError::Timeout) if timeout.is_none() => {}
                other => panic!("the send ended otherwise: {:?}", other.map(|r| r.status())),
            }
            let after = get(&client, &server, "/").await.unwrap();
            assert_eq!(after.status(), StatusCode::OK);
        }
        server.shutdown(Duration::from_millis(100)).await;
    });
}

/// An expired connection gives its place to the next send.
#[test]
fn an_expired_connection_leaves_its_place_free() {
    run(|handle| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(&seen, Config::default()).await;
        let client = client(ClientConfig {
            max_connections_per_authority: Some(1),
            idle_timeout: Duration::from_millis(20),
            ..ClientConfig::default()
        });
        for _ in 0..2 {
            let response = get(&*client, &server, "/").await.unwrap();
            response.into_body().collect(64).await.unwrap();
            handle
                .sleep_until(handle.now() + Duration::from_millis(40))
                .await;
        }
        server.shutdown(Duration::from_millis(100)).await;
    });
}

/// A handler's place comes back when it panics and when its client leaves.
#[test]
fn a_handlers_place_comes_back_after_a_panic_and_a_disconnect() {
    run(|handle| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(
            &seen,
            Config {
                max_handlers: Some(1),
                ..Config::default()
            },
        )
        .await;
        let client = client(ClientConfig::default());
        let panicked = get(&*client, &server, "/panic").await.unwrap();
        assert_eq!(panicked.status(), StatusCode::INTERNAL_SERVER_ERROR);

        let leaving = CancellationToken::new();
        let token = leaving.clone();
        let stopper = Arc::clone(&seen);
        let waiter = handle.clone();
        let started = seen.started.load(Ordering::SeqCst);
        handle.spawn(async move {
            until(&waiter, || stopper.started.load(Ordering::SeqCst) > started).await;
            token.cancel();
        });
        let mut request = Request::new(Body::empty());
        *request.uri_mut() = format!("http://{}/wait", server.local_addr())
            .parse()
            .unwrap();
        let options = SendOptions {
            deadline: None,
            cancel: Some(leaving),
        };
        assert!(matches!(
            client.send(request, options).await,
            Err(HttpError::Cancelled)
        ));
        eventually_ok(&handle, &client, &server, "/").await;
        server.shutdown(Duration::from_millis(100)).await;
    });
}

/// A stream's place comes back when its body fails, when its handler panics, and when the request is over, however long
/// its context is kept.
#[test]
fn a_streams_place_comes_back_however_the_stream_ends() {
    run(|handle| async move {
        let seen = Arc::new(Seen::default());
        let server = serve(
            &seen,
            Config {
                max_streams: Some(1),
                ..Config::default()
            },
        )
        .await;
        let client = client(ClientConfig::default());

        if let Ok(response) = get(&*client, &server, "/fail").await {
            let _ = response.into_body().collect(64).await;
        }
        let panicked = eventually(&handle, &client, &server, "/panic-reserved").await;
        assert_eq!(panicked, StatusCode::INTERNAL_SERVER_ERROR);
        eventually_ok(&handle, &client, &server, "/keep").await;
        assert!(
            seen.kept
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|context| context.reserve_stream().is_err()),
            "a request that is over takes no place"
        );
        eventually_ok(&handle, &client, &server, "/stream").await;
        server.shutdown(Duration::from_millis(100)).await;
    });
}

/// Asks until the answer is not a refusal for want of a place, and returns its status.
async fn eventually<C: Connector>(
    handle: &RuntimeHandle,
    client: &Client<C>,
    server: &Server,
    path: &str,
) -> StatusCode {
    loop {
        let status = get(client, server, path).await.unwrap().status();
        if status != StatusCode::TOO_MANY_REQUESTS && status != StatusCode::SERVICE_UNAVAILABLE {
            return status;
        }
        handle
            .sleep_until(handle.now() + Duration::from_millis(5))
            .await;
    }
}

async fn eventually_ok<C: Connector>(
    handle: &RuntimeHandle,
    client: &Client<C>,
    server: &Server,
    path: &str,
) {
    assert_eq!(
        eventually(handle, client, server, path).await,
        StatusCode::OK
    );
}
