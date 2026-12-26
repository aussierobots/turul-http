//! What a server does about a peer that stalls, in a TLS handshake or in reading, on each backend, plain and TLS.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures_io::{AsyncRead, AsyncWrite};
use turul_http::hyper::{Config, Server};
use turul_http::tls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use turul_http::tls::rustls::{ClientConfig, RootCertStore, ServerConfig, crypto};
use turul_http::tls::{TlsConnector, TlsListener};
use turul_http::{Body, Connector, Handler, Request, RequestContext, Response, Uri};
use turul_rt::net::{Net, TcpListener, TcpStream};
use turul_rt::{Runtime, RuntimeHandle};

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

/// A server's configuration with a fresh certificate for `localhost`, and a client's that trusts it.
fn configs() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let certificate = made.cert.der().clone();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let server = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(certificate).unwrap();
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (Arc::new(server), Arc::new(client))
}

/// A client's end of a connection, over TLS or not.
trait Raw: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Raw for T {}

async fn start<H: Handler>(tls: Option<&Arc<ServerConfig>>, handler: H, config: Config) -> Server {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
    let builder = Server::builder().handler(handler).config(config);
    match tls {
        Some(tls) => builder
            .listener(TlsListener::new(listener, Arc::clone(tls)).unwrap())
            .build(),
        None => builder.listener(listener).build(),
    }
    .unwrap()
}

/// Connects to `server` and asks for `/`, leaving the answer unread.
async fn ask(tls: Option<&Arc<ClientConfig>>, server: &Server) -> Box<dyn Raw> {
    let port = server.local_addr().port();
    let net = Net::current().expect("inside a runtime");
    let mut io: Box<dyn Raw> = match tls {
        Some(tls) => {
            let uri: Uri = format!("https://localhost:{port}/").parse().unwrap();
            let connector = TlsConnector::new(net, Arc::clone(tls)).unwrap();
            Box::new(connector.connect(&uri).await.unwrap())
        }
        None => Box::new(TcpStream::connect("127.0.0.1", port).await.unwrap()),
    };
    let mut request: &[u8] = b"GET / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n";
    while !request.is_empty() {
        let wrote = poll_fn(|cx| Pin::new(&mut io).poll_write(cx, request))
            .await
            .unwrap();
        request = &request[wrote..];
    }
    poll_fn(|cx| Pin::new(&mut io).poll_flush(cx))
        .await
        .unwrap();
    io
}

/// Reads until the connection ends, pausing after each `pause_every` bytes, and counts what came.
async fn drain(handle: &RuntimeHandle, io: &mut Box<dyn Raw>, pause_every: usize) -> usize {
    let mut buffer = vec![0; 64 * 1024];
    let (mut total, mut since) = (0, 0);
    loop {
        match poll_fn(|cx| Pin::new(&mut *io).poll_read(cx, &mut buffer)).await {
            Ok(0) | Err(_) => return total,
            Ok(read) => {
                total += read;
                since += read;
            }
        }
        if since >= pause_every {
            since = 0;
            pause(handle, 200).await;
        }
    }
}

async fn pause(handle: &RuntimeHandle, millis: u64) {
    handle
        .sleep_until(handle.now() + Duration::from_millis(millis))
        .await;
}

/// The two ends' TLS, or none.
type Ends = (Option<Arc<ServerConfig>>, Option<Arc<ClientConfig>>);

fn both() -> [Ends; 2] {
    let (server, client) = configs();
    [(None, None), (Some(server), Some(client))]
}

const LARGE: usize = 16 << 20;

async fn large(_: Request<Body>, _: RequestContext) -> Response<Body> {
    Response::new(Body::from(vec![0u8; LARGE]))
}

async fn shutdown_takes(handle: &RuntimeHandle, server: Server) -> Duration {
    let began = handle.now();
    server.shutdown(Duration::from_secs(3)).await;
    handle.now().saturating_duration_since(began)
}

#[test]
fn a_silent_tls_peer_does_not_hold_shutdown() {
    run(|handle| async move {
        let (server_config, _) = configs();
        let server = start(Some(&server_config), large, Config::default()).await;
        let _silent = TcpStream::connect("127.0.0.1", server.local_addr().port())
            .await
            .unwrap();
        pause(&handle, 200).await;
        let took = shutdown_takes(&handle, server).await;
        assert!(took < Duration::from_secs(1), "shutdown took {took:?}");
    })
}

/// Shutdown at every stage of a handshake: not begun, part sent, under way and done.
#[test]
fn a_handshake_under_way_does_not_hold_shutdown() {
    run(|handle| async move {
        let (server_config, client_config) = configs();
        for wait in [0, 0, 1, 1, 2, 5, 10, 50] {
            let server = start(Some(&server_config), large, Config::default()).await;
            let uri: Uri = format!("https://localhost:{}/", server.local_addr().port())
                .parse()
                .unwrap();
            let net = Net::current().unwrap();
            let connector = TlsConnector::new(net, Arc::clone(&client_config)).unwrap();
            let client = handle.spawn(connector.connect(&uri));
            let mut half = TcpStream::connect("127.0.0.1", server.local_addr().port())
                .await
                .unwrap();
            // The start of a ClientHello's record.
            poll_fn(|cx| Pin::new(&mut half).poll_write(cx, &[22, 3, 1, 2, 0, 1]))
                .await
                .unwrap();
            pause(&handle, wait).await;
            let took = shutdown_takes(&handle, server).await;
            assert!(took < Duration::from_secs(1), "after {wait} ms: {took:?}");
            drop(client);
        }
    })
}

#[test]
fn a_peer_that_stops_reading_gives_up_its_place() {
    run(|handle| async move {
        for (server_config, client_config) in both() {
            let config = Config {
                max_connections: Some(1),
                write_timeout: Some(Duration::from_millis(500)),
                ..Config::default()
            };
            let server = start(server_config.as_ref(), large, config).await;
            let mut stalled = ask(client_config.as_ref(), &server).await;
            pause(&handle, 1_500).await;
            let mut next = ask(client_config.as_ref(), &server).await;
            let served = drain(&handle, &mut next, usize::MAX).await;
            assert!(served >= LARGE, "tls {}: {served}", client_config.is_some());
            let cut = drain(&handle, &mut stalled, usize::MAX).await;
            assert!(cut < LARGE, "tls {}: {cut}", client_config.is_some());
        }
    })
}

/// A reader fast enough that the socket takes more within the limit, though it pauses, gets all of a response that takes
/// longer than the limit.
#[test]
fn a_slow_reader_is_not_cut_off() {
    run(|handle| async move {
        for (server_config, client_config) in both() {
            let config = Config {
                write_timeout: Some(Duration::from_secs(1)),
                ..Config::default()
            };
            let server = start(server_config.as_ref(), large, config).await;
            let mut io = ask(client_config.as_ref(), &server).await;
            let began = handle.now();
            let got = drain(&handle, &mut io, 1 << 20).await;
            assert!(got >= LARGE, "tls {}: {got}", client_config.is_some());
            assert!(handle.now().saturating_duration_since(began) > Duration::from_secs(2));
        }
    })
}

/// A stream with nothing to send is not a stalled write.
#[test]
fn a_silent_stream_is_not_cut_off() {
    run(|handle| async move {
        for (server_config, client_config) in both() {
            let timer = handle.clone();
            let later = move |_: Request<Body>, _: RequestContext| {
                let timer = timer.clone();
                async move {
                    let (sender, body) = Body::channel(4, 1024);
                    let pausing = timer.clone();
                    timer.spawn(async move {
                        let _ = sender.send(Bytes::from_static(b"first")).await;
                        pause(&pausing, 900).await;
                        let _ = sender.send(Bytes::from_static(b"second")).await;
                    });
                    Response::new(body)
                }
            };
            let config = Config {
                write_timeout: Some(Duration::from_millis(300)),
                ..Config::default()
            };
            let server = start(server_config.as_ref(), later, config).await;
            let mut io = ask(client_config.as_ref(), &server).await;
            let mut all = Vec::new();
            let mut buffer = [0; 1024];
            while let Ok(read @ 1..) =
                poll_fn(|cx| Pin::new(&mut io).poll_read(cx, &mut buffer)).await
            {
                all.extend_from_slice(&buffer[..read]);
            }
            let seen = String::from_utf8_lossy(&all);
            assert!(seen.contains("second"), "{seen}");
        }
    })
}

/// Cutting a peer off ends its request: what was producing its response is told.
#[test]
fn a_cut_off_request_is_cancelled() {
    run(|handle| async move {
        for (server_config, client_config) in both() {
            let cancelled = Arc::new(AtomicBool::new(false));
            let (seen, timer) = (Arc::clone(&cancelled), handle.clone());
            let endless = move |_: Request<Body>, cx: RequestContext| {
                let (seen, timer) = (Arc::clone(&seen), timer.clone());
                async move {
                    let (sender, body) = Body::channel(1, 64 * 1024);
                    timer.spawn(async move {
                        while sender.send(Bytes::from(vec![0; 64 * 1024])).await.is_ok() {}
                        cx.cancelled().await;
                        seen.store(true, Ordering::SeqCst);
                    });
                    Response::new(body)
                }
            };
            let config = Config {
                write_timeout: Some(Duration::from_millis(300)),
                ..Config::default()
            };
            let server = start(server_config.as_ref(), endless, config).await;
            let _stalled = ask(client_config.as_ref(), &server).await;
            pause(&handle, 1_500).await;
            assert!(cancelled.load(Ordering::SeqCst));
        }
    })
}

/// The write limit is not the handshake's: a peer that has not begun is left to the header read timeout.
#[test]
fn a_handshake_is_not_a_stalled_write() {
    run(|handle| async move {
        let (server_config, _) = configs();
        let config = Config {
            write_timeout: Some(Duration::from_millis(100)),
            ..Config::default()
        };
        let server = start(Some(&server_config), large, config).await;
        let mut silent = TcpStream::connect("127.0.0.1", server.local_addr().port())
            .await
            .unwrap();
        let mut byte = [0];
        let read = poll_fn(|cx| Pin::new(&mut silent).poll_read(cx, &mut byte));
        assert!(
            handle
                .clone()
                .timeout(Duration::from_millis(600), read)
                .await
                .is_err(),
            "the connection was closed"
        );
    })
}

#[test]
fn without_a_write_limit_a_stalled_peer_is_kept() {
    run(|handle| async move {
        for (server_config, client_config) in both() {
            let config = Config {
                write_timeout: None,
                ..Config::default()
            };
            let server = start(server_config.as_ref(), large, config).await;
            let mut io = ask(client_config.as_ref(), &server).await;
            pause(&handle, 1_000).await;
            let got = drain(&handle, &mut io, usize::MAX).await;
            assert!(got >= LARGE, "tls {}: {got}", client_config.is_some());
        }
    })
}
