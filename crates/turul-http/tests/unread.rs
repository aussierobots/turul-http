//! `Config::unread_body_timeout`: a request body nobody takes, under a response that has begun, on each backend, plain
//! and TLS.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_io::{AsyncRead, AsyncWrite};
use turul_http::hyper::{Config, Server};
use turul_http::tls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use turul_http::tls::rustls::{ClientConfig, RootCertStore, ServerConfig, crypto};
use turul_http::tls::{TlsConnector, TlsListener};
use turul_http::{Body, BodySender, Connector, Request, RequestContext, Response, StatusCode, Uri};
use turul_rt::net::{Net, TcpListener, TcpStream};
use turul_rt::{Runtime, RuntimeHandle};

/// The limit the servers here are given. A wait of several times this is "for ever".
const LIMIT: Duration = Duration::from_millis(300);

/// A request body larger than hyper takes in unasked, and one that it does take in.
const LARGE: usize = 64 * 1024;
const SMALL: usize = 1024;

/// What `/amplify` sends for each frame it takes.
const AMPLIFIED: usize = 4 << 20;

/// Runs `check` on every backend, plain and over TLS.
fn run<F: Future<Output = ()>>(check: impl Fn(RuntimeHandle, Ends) -> F) {
    let (server, client) = configs();
    for backend in ["native", "tokio"] {
        for tls in [None, Some((Arc::clone(&server), Arc::clone(&client)))] {
            let runtime = Runtime::builder()
                .backend(backend)
                .worker_threads(2)
                .build()
                .expect("runtime builds");
            let handle = runtime.handle();
            runtime.block_on(async {
                handle
                    .clone()
                    .timeout(Duration::from_secs(30), check(handle, tls))
                    .await
                    .expect("finished within its limit");
            })
        }
    }
}

type Ends = Option<(Arc<ServerConfig>, Arc<ClientConfig>)>;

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

#[derive(Default)]
struct Seen {
    /// Requests whose scope has ended.
    ended: AtomicUsize,
    /// Request body bytes the handler's reader took.
    read: AtomicUsize,
    /// The sender of the last response, so that a test says what it carries.
    sender: Mutex<Option<BodySender>>,
}

struct Ended(Arc<Seen>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.ended.fetch_add(1, Ordering::SeqCst);
    }
}

/// Every path answers with a stream that writes nothing unless the test says so. What happens to the request body:
/// `/hold` keeps it unread, `/drop` drops it, `/read` reads it before answering, `/after` reads it after answering,
/// `/slowly` reads it after answering with a pause after each frame, and `/beat` keeps it unread under a keep-alive.
async fn serve(seen: Arc<Seen>, request: Request<Body>, cx: RequestContext) -> Response<Body> {
    if cx.reserve_stream().is_err() {
        let mut full = Response::new(Body::empty());
        *full.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        return full;
    }
    let path = request.uri().path().to_owned();
    let mut body = Some(request.into_body());
    // Dropped before the answer: `/drop-wait` never answers, `/drop-late` answers whole after a moment.
    if path == "/drop-wait" || path == "/drop-late" {
        drop(body.take());
        let _ended = Ended(Arc::clone(&seen));
        if path == "/drop-wait" {
            std::future::pending::<()>().await;
        }
        pause(&RuntimeHandle::current(), LIMIT / 3).await;
        return Response::new(Body::from("done"));
    }
    if path == "/drop" {
        body = None;
    }
    if path == "/read" {
        let all = body.take().unwrap().collect(1 << 20).await.unwrap();
        seen.read.fetch_add(all.len(), Ordering::SeqCst);
    }
    let (sender, mut response) = Body::channel(4, 64 * 1024);
    if path == "/beat" {
        response = response.heartbeat(Duration::from_millis(50), Bytes::from_static(b":\n\n"));
    }
    let mut sender = Some(sender);
    // `/amplify` answers each frame it takes with much more, as fast as the client takes it.
    let amplified = (path == "/amplify").then(|| sender.take().unwrap());
    *seen.sender.lock().unwrap() = sender;
    let ended = Ended(Arc::clone(&seen));
    let pause = if path == "/slowly" {
        LIMIT / 3
    } else {
        Duration::ZERO
    };
    let reads = path == "/after" || path == "/slowly";
    cx.spawn(async move {
        let _ended = ended;
        if let Some(sender) = amplified
            && let Some(mut body) = body.take()
        {
            let out = Bytes::from(vec![b'b'; AMPLIFIED]);
            while let Some(Ok(frame)) =
                poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
            {
                if let Ok(data) = frame.into_data() {
                    seen.read.fetch_add(data.len(), Ordering::SeqCst);
                    sender.send(out.clone()).await.unwrap();
                }
            }
            return;
        }
        let runtime = RuntimeHandle::current();
        if reads && let Some(mut body) = body.take() {
            while let Some(Ok(frame)) =
                poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
            {
                if let Ok(data) = frame.into_data() {
                    seen.read.fetch_add(data.len(), Ordering::SeqCst);
                }
                runtime.sleep_until(runtime.now() + pause).await;
            }
        }
        let _held = body;
        std::future::pending::<()>().await;
    });
    Response::new(response)
}

async fn start(tls: &Ends, seen: &Arc<Seen>, config: Config) -> Server {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
    let seen = Arc::clone(seen);
    let builder = Server::builder()
        .handler(move |request, cx| serve(Arc::clone(&seen), request, cx))
        .config(config);
    match tls {
        Some((server, _)) => builder
            .listener(TlsListener::new(listener, Arc::clone(server)).unwrap())
            .build(),
        None => builder.listener(listener).build(),
    }
    .unwrap()
}

fn limited(unread_body_timeout: Option<Duration>) -> Config {
    Config {
        unread_body_timeout,
        max_streams: Some(1),
        ..Config::default()
    }
}

trait Raw: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Raw for T {}

async fn send(io: &mut Box<dyn Raw>, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let wrote = poll_fn(|cx| Pin::new(&mut *io).poll_write(cx, bytes))
            .await
            .unwrap();
        bytes = &bytes[wrote..];
    }
    poll_fn(|cx| Pin::new(&mut *io).poll_flush(cx))
        .await
        .unwrap();
}

async fn connect(tls: &Ends, server: &Server) -> Box<dyn Raw> {
    let port = server.local_addr().port();
    let net = Net::current().expect("inside a runtime");
    match tls {
        Some((_, client)) => {
            let uri: Uri = format!("https://localhost:{port}/").parse().unwrap();
            let connector = TlsConnector::new(net, Arc::clone(client)).unwrap();
            Box::new(connector.connect(&uri).await.unwrap())
        }
        None => Box::new(TcpStream::connect("127.0.0.1", port).await.unwrap()),
    }
}

/// Posts to `path`, declaring `declared` bytes of body and sending `sent` of them, and reads the response head.
async fn post(
    tls: &Ends,
    server: &Server,
    path: &str,
    declared: usize,
    sent: usize,
) -> (Box<dyn Raw>, String) {
    post_with(tls, server, path, "", declared, sent).await
}

/// As [`post`], with more header lines.
async fn post_with(
    tls: &Ends,
    server: &Server,
    path: &str,
    headers: &str,
    declared: usize,
    sent: usize,
) -> (Box<dyn Raw>, String) {
    let mut io = connect(tls, server).await;
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: localhost\r\ncontent-length: {declared}\r\n{headers}\r\n"
    );
    send(&mut io, head.as_bytes()).await;
    send(&mut io, &vec![b'a'; sent]).await;
    let mut answer = Vec::new();
    let mut buffer = [0; 1024];
    while !answer.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = poll_fn(|cx| Pin::new(&mut *io).poll_read(cx, &mut buffer))
            .await
            .unwrap();
        assert!(read > 0, "closed before the head");
        answer.extend_from_slice(&buffer[..read]);
    }
    (io, String::from_utf8_lossy(&answer).into_owned())
}

async fn pause(handle: &RuntimeHandle, time: Duration) {
    handle.sleep_until(handle.now() + time).await;
}

/// Whether `count` requests have ended within four limits.
async fn ended(handle: &RuntimeHandle, seen: &Seen, count: usize) -> bool {
    for _ in 0..24 {
        if seen.ended.load(Ordering::SeqCst) >= count {
            return true;
        }
        pause(handle, LIMIT / 6).await;
    }
    false
}

#[test]
fn a_held_unread_body_ends_the_connection_and_frees_its_places() {
    run(|handle, tls| async move {
        // Part of the body still to come, and all of it sent.
        for sent in [SMALL, LARGE] {
            let seen = Arc::new(Seen::default());
            let server = start(&tls, &seen, limited(Some(LIMIT))).await;
            let began = handle.now();
            let (client, head) = post(&tls, &server, "/hold", LARGE, sent).await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            drop(client);
            assert!(ended(&handle, &seen, 1).await, "sent {sent}: still held");
            assert!(handle.now().duration_since(began) >= LIMIT);
            let (_next, head) = post(&tls, &server, "/read", 0, 0).await;
            assert!(
                head.starts_with("HTTP/1.1 200"),
                "the stream's place: {head}"
            );
            server.shutdown(Duration::ZERO).await;
        }
    });
}

#[test]
fn keep_alives_are_not_progress() {
    run(|handle, tls| async move {
        let seen = Arc::new(Seen::default());
        let server = start(&tls, &seen, limited(Some(LIMIT))).await;
        // The client stays, and reads nothing of its body's answer.
        let (_client, _) = post(&tls, &server, "/beat", LARGE, LARGE).await;
        assert!(ended(&handle, &seen, 1).await);
        server.shutdown(Duration::ZERO).await;
    });
}

#[test]
fn a_read_body_a_dropped_one_and_none_leave_a_silent_stream_alone() {
    run(|handle, tls| async move {
        for (path, declared) in [
            ("/read", LARGE),
            ("/after", LARGE),
            ("/drop", SMALL),
            ("/drop", LARGE),
            ("/hold", 0),
        ] {
            let seen = Arc::new(Seen::default());
            let server = start(&tls, &seen, limited(Some(LIMIT))).await;
            let (client, _) = post(&tls, &server, path, declared, declared).await;
            pause(&handle, LIMIT * 4).await;
            assert_eq!(
                seen.ended.load(Ordering::SeqCst),
                0,
                "{path} {declared}: cut"
            );
            // And the client leaving is still seen, with nothing written.
            drop(client);
            assert!(
                ended(&handle, &seen, 1).await,
                "{path} {declared}: not seen to leave"
            );
            server.shutdown(Duration::ZERO).await;
        }
    });
}

#[test]
fn an_upload_that_pauses_while_its_reader_waits_is_not_cut() {
    run(|handle, tls| async move {
        let seen = Arc::new(Seen::default());
        let server = start(&tls, &seen, limited(Some(LIMIT))).await;
        let (mut client, _) = post(&tls, &server, "/after", SMALL * 2, SMALL).await;
        pause(&handle, LIMIT * 4).await;
        assert_eq!(
            seen.ended.load(Ordering::SeqCst),
            0,
            "cut while the reader waited"
        );
        send(&mut client, &vec![b'a'; SMALL]).await;
        pause(&handle, LIMIT).await;
        assert_eq!(seen.read.load(Ordering::SeqCst), SMALL * 2);
        assert_eq!(seen.ended.load(Ordering::SeqCst), 0);
        server.shutdown(Duration::ZERO).await;
    });
}

#[test]
fn a_reader_that_takes_within_the_limit_is_not_cut() {
    run(|handle, tls| async move {
        let seen = Arc::new(Seen::default());
        let server = start(&tls, &seen, limited(Some(LIMIT))).await;
        // Read frame by frame with a third of the limit between them, for several limits in all.
        let large = 8 * LARGE;
        let began = handle.now();
        let (_client, _) = post(&tls, &server, "/slowly", large, large).await;
        while seen.read.load(Ordering::SeqCst) < large {
            assert_eq!(seen.ended.load(Ordering::SeqCst), 0, "cut while reading");
            pause(&handle, LIMIT / 6).await;
        }
        assert!(handle.now().duration_since(began) > LIMIT);
        server.shutdown(Duration::ZERO).await;
    });
}

#[test]
fn without_the_limit_the_connection_is_held() {
    run(|handle, tls| async move {
        let seen = Arc::new(Seen::default());
        let server = start(&tls, &seen, limited(None)).await;
        let (client, _) = post(&tls, &server, "/hold", LARGE, LARGE).await;
        drop(client);
        pause(&handle, LIMIT * 4).await;
        assert_eq!(seen.ended.load(Ordering::SeqCst), 0);
        server.shutdown(Duration::ZERO).await;
    });
}

#[test]
fn the_default_is_thirty_seconds_and_no_time_is_refused() {
    assert_eq!(
        Config::default().unread_body_timeout,
        Some(Duration::from_secs(30))
    );
    run(|_, tls| async move {
        if tls.is_some() {
            return;
        }
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let seen = Arc::new(Seen::default());
        let built = Server::builder()
            .listener(listener)
            .handler(move |request, cx| serve(Arc::clone(&seen), request, cx))
            .config(limited(Some(Duration::ZERO)))
            .build();
        assert!(built.is_err());
    });
}

#[test]
fn a_client_that_leaves_part_way_through_a_dropped_body_ends_the_request() {
    run(|handle, tls| async move {
        // Nothing of it sent, a part that hyper takes in, and more than that.
        for (sent, expect) in [
            (0, ""),
            (SMALL, ""),
            (LARGE / 2, ""),
            (0, "expect: 100-continue\r\n"),
        ] {
            let seen = Arc::new(Seen::default());
            let server = start(&tls, &seen, limited(Some(LIMIT))).await;
            let (client, head) = post_with(&tls, &server, "/drop", expect, LARGE, sent).await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            drop(client);
            assert!(
                ended(&handle, &seen, 1).await,
                "sent {sent} {expect:?}: still held"
            );
            server.shutdown(Duration::ZERO).await;
        }
    });
}

#[test]
fn a_reader_held_back_by_a_slow_client_is_not_cut() {
    run(|handle, tls| async move {
        let seen = Arc::new(Seen::default());
        let server = start(&tls, &seen, limited(Some(LIMIT))).await;
        let (mut client, _) = post(&tls, &server, "/amplify", LARGE * 2, LARGE * 2).await;
        // Read with pauses shorter than any stall, for several limits, to the end of the response.
        let mut buffer = vec![0; 64 * 1024];
        let (mut total, mut since) = (0, 0);
        let mut tail = Vec::new();
        while !tail.ends_with(b"\r\n0\r\n\r\n") {
            let read = poll_fn(|cx| Pin::new(&mut client).poll_read(cx, &mut buffer))
                .await
                .unwrap();
            assert!(read > 0, "cut after {total} bytes");
            total += read;
            since += read;
            tail.extend_from_slice(&buffer[..read]);
            tail.drain(..tail.len().saturating_sub(7));
            if since >= AMPLIFIED / 8 {
                since = 0;
                pause(&handle, LIMIT * 2 / 3).await;
            }
        }
        assert!(total > AMPLIFIED);
        server.shutdown(Duration::ZERO).await;
    });
}

#[test]
fn a_client_that_leaves_after_its_body_was_dropped_before_the_answer_ends_the_request() {
    run(|handle, tls| async move {
        let seen = Arc::new(Seen::default());
        let server = start(&tls, &seen, limited(Some(LIMIT))).await;
        let mut client = connect(&tls, &server).await;
        send(
            &mut client,
            b"POST /drop-wait HTTP/1.1\r\nhost: localhost\r\ntransfer-encoding: chunked\r\n\r\n\
              5\r\nhello\r\n0\r\n\r\n",
        )
        .await;
        pause(&handle, LIMIT / 3).await;
        drop(client);
        assert!(ended(&handle, &seen, 1).await, "the handler still waits");
        server.shutdown(Duration::ZERO).await;
    });
}

#[test]
fn an_answer_that_leaves_a_dropped_body_unfinished_says_the_connection_closes() {
    run(|_, tls| async move {
        for (expect, sent) in [("", SMALL), ("expect: 100-continue\r\n", 0)] {
            let seen = Arc::new(Seen::default());
            let server = start(&tls, &seen, limited(Some(LIMIT))).await;
            let (_client, head) = post_with(&tls, &server, "/drop-late", expect, LARGE, sent).await;
            let head = head.to_ascii_lowercase();
            assert!(head.contains("connection: close"), "{expect:?}: {head}");
            server.shutdown(Duration::ZERO).await;
        }
    });
}
