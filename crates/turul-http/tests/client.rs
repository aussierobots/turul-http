//! The pooled client and the server's own limits, over loopback on each backend.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::{
    Body, Connector, HttpClient, HttpError, Listener, Request, RequestContext, Response,
    SendOptions, TcpConnector, Uri,
};
use turul_rt::net::{Net, TcpListener};
use turul_rt::{BoxFuture, Runtime, RuntimeHandle};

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
