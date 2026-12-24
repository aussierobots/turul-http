//! Server-sent events over real connections on each backend, in the clear and over TLS.

use std::sync::Arc;

use turul_http::tls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use turul_http::tls::rustls::{ClientConfig, RootCertStore, ServerConfig, crypto};

/// A server's configuration with a fresh certificate for the loopback address, and a client's that trusts it.
fn loopback_tls() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let made = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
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

macro_rules! suite {
    ($module:ident, $backend:literal, $tls:literal) => {
        mod $module {
            use http_body::Body as _;
            use std::future::poll_fn;
            use std::pin::Pin;
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
            use std::task::{Context, Poll};
            use std::time::Duration;
            use turul_http::conformance::{SocketTransport, TlsSocketTransport, Transport};
            use turul_http::hyper::{ClientConfig, Config};
            use turul_http::{
                Body, Handler, Limits, Request, RequestContext, Response, SendOptions, Uri,
            };
            use turul_rt::net::TcpListener;
            use turul_rt::{BoxFuture, Runtime, RuntimeHandle};
            use turul_sse::{Decoder, Event, EventStream, Item, SendError, StreamConfig};

            type Listen = fn() -> BoxFuture<'static, std::io::Result<TcpListener>>;

            fn listen() -> BoxFuture<'static, std::io::Result<TcpListener>> {
                Box::pin(TcpListener::bind(([127, 0, 0, 1], 0).into()))
            }

            fn run<F: std::future::Future>(
                check: impl FnOnce(Arc<dyn Transport>) -> F,
            ) -> F::Output {
                let runtime = Runtime::builder()
                    .backend($backend)
                    .worker_threads(4)
                    .build()
                    .expect("runtime builds");
                let (handle, net) = (runtime.handle(), runtime.net());
                let transport: Arc<dyn Transport> = if $tls {
                    let (server, client) = super::loopback_tls();
                    let tls =
                        TlsSocketTransport::new(handle, net, listen as Listen, server, client);
                    Arc::new(tls)
                } else {
                    Arc::new(SocketTransport::new(handle, net, listen as Listen))
                };
                let handle = runtime.handle();
                runtime.block_on(async move {
                    handle
                        .timeout(Duration::from_secs(30), check(transport))
                        .await
                        .expect("the test finished within its limit")
                })
            }

            struct EndedOnDrop(Arc<AtomicBool>);

            impl Drop for EndedOnDrop {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }

            fn tick(index: usize) -> Event {
                Event {
                    id: Some(index.to_string()),
                    event: Some("tick".into()),
                    data: format!("number {index}"),
                    retry: None,
                }
            }

            async fn pause(milliseconds: u64) {
                let runtime = RuntimeHandle::current();
                runtime
                    .sleep_until(runtime.now() + Duration::from_millis(milliseconds))
                    .await;
            }

            fn uri(addr: std::net::SocketAddr) -> Uri {
                format!("http://{addr}/events").parse().unwrap()
            }

            /// Serves `/events`: `producer` runs on the request scope and feeds the stream.
            fn events_handler<P, Fut>(config: StreamConfig, producer: P) -> Arc<dyn Handler>
            where
                P: Fn(turul_sse::EventSender, RequestContext) -> Fut + Send + Sync + 'static,
                Fut: std::future::Future<Output = ()> + Send + 'static,
            {
                let producer = Arc::new(producer);
                Arc::new(move |_request: Request<Body>, cx: RequestContext| {
                    let producer = Arc::clone(&producer);
                    async move {
                        let (sender, body) = EventStream::channel(config, cx.shutdown());
                        cx.spawn(producer(sender, cx.clone()));
                        let mut response = Response::new(body);
                        response
                            .headers_mut()
                            .insert("content-type", "text/event-stream".parse().unwrap());
                        response
                    }
                })
            }

            async fn read_events(mut body: Body, want: usize) -> (Vec<Event>, String) {
                let mut decoder = Decoder::new();
                let mut events = Vec::new();
                let mut raw = String::new();
                while events.len() < want {
                    let Some(frame) =
                        poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
                    else {
                        break;
                    };
                    let Ok(data) = frame.expect("frame").into_data() else {
                        continue;
                    };
                    raw.push_str(&String::from_utf8_lossy(&data));
                    for item in decoder.push(data).unwrap() {
                        if let Item::Event(event) = item {
                            events.push(event);
                        }
                    }
                }
                (events, raw)
            }

            #[test]
            fn events_arrive_in_order_through_a_real_connection() {
                run(|transport| async move {
                    let handler =
                        events_handler(StreamConfig::default(), |sender, _cx| async move {
                            for index in 0..5 {
                                sender.send(&tick(index)).await.unwrap();
                            }
                        });
                    let server = transport.serve(handler, Config::default()).await.unwrap();
                    let client = transport.client(ClientConfig::default());
                    let response = client
                        .send(
                            Request::builder()
                                .uri(uri(server.local_addr()))
                                .body(Body::empty())
                                .unwrap(),
                            SendOptions::default(),
                        )
                        .await
                        .unwrap();
                    assert_eq!(response.headers()["content-type"], "text/event-stream");
                    let (events, _) = read_events(response.into_body(), 5).await;
                    assert_eq!(events, (0..5).map(tick).collect::<Vec<_>>());
                    server.shutdown(Duration::from_secs(1)).await;
                });
            }

            /// The published streaming operations of both protocols are POST requests, so the stream is decoded from
            /// the response to one.
            #[test]
            fn a_post_request_is_answered_with_an_event_stream() {
                run(|transport| async move {
                    let handler: Arc<dyn Handler> =
                        Arc::new(|request: Request<Body>, cx: RequestContext| async move {
                            assert_eq!(request.method(), turul_http::Method::POST);
                            let text = request.into_body().collect(1024).await.expect("a body");
                            let (sender, body) =
                                EventStream::channel(StreamConfig::default(), cx.shutdown());
                            cx.spawn(async move {
                                for index in 0..3 {
                                    let event = Event {
                                        id: Some(index.to_string()),
                                        event: Some("echo".into()),
                                        data: format!("{}:{index}", String::from_utf8_lossy(&text)),
                                        retry: None,
                                    };
                                    sender.send(&event).await.unwrap();
                                }
                            });
                            let mut response = Response::new(body);
                            response
                                .headers_mut()
                                .insert("content-type", "text/event-stream".parse().unwrap());
                            response
                        });
                    let server = transport.serve(handler, Config::default()).await.unwrap();
                    let client = transport.client(ClientConfig::default());
                    let response = client
                        .send(
                            Request::builder()
                                .method("POST")
                                .uri(uri(server.local_addr()))
                                .body(Body::from("question"))
                                .unwrap(),
                            SendOptions::default(),
                        )
                        .await
                        .unwrap();
                    assert_eq!(response.headers()["content-type"], "text/event-stream");
                    let (events, _) = read_events(response.into_body(), 3).await;
                    let expected: Vec<Event> = (0..3)
                        .map(|index| Event {
                            id: Some(index.to_string()),
                            event: Some("echo".into()),
                            data: format!("question:{index}"),
                            retry: None,
                        })
                        .collect();
                    assert_eq!(events, expected);
                    server.shutdown(Duration::from_secs(1)).await;
                });
            }

            /// An event larger than a body frame, with a producer that gets one turn and is then held up for longer
            /// than a keep-alive: nothing may land inside the event, neither a keep-alive nor another sender's event.
            #[test]
            fn nothing_falls_inside_an_event_larger_than_a_frame() {
                run(|_| async move {
                    let config = StreamConfig {
                        limits: Limits {
                            max_frame_bytes: 8,
                            ..Limits::default()
                        },
                        capacity: 1,
                        keep_alive: Duration::from_millis(20),
                        ..StreamConfig::default()
                    };
                    let (sender, mut body) =
                        EventStream::channel(config, &turul_rt::CancellationToken::new());
                    let (first, second) = (tick(1), tick(2));
                    let mut sends = [
                        Some(Box::pin(sender.send(&first))),
                        Some(Box::pin(sender.send(&second))),
                    ];
                    let mut turn = |cx: &mut Context<'_>| {
                        for send in &mut sends {
                            if let Some(sending) = send
                                && let Poll::Ready(sent) = sending.as_mut().poll(cx)
                            {
                                sent.unwrap();
                                *send = None;
                            }
                        }
                    };
                    poll_fn(|cx| {
                        turn(cx);
                        Poll::Ready(())
                    })
                    .await;
                    let mut raw = Vec::new();
                    for _ in 0..2 {
                        let frame = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
                        raw.extend_from_slice(&frame.unwrap().unwrap().into_data().unwrap());
                    }
                    let mut decoder = Decoder::new();
                    let mut items = decoder.push(raw.into()).unwrap();
                    while items.len() < 2 {
                        let frame = poll_fn(|cx| {
                            turn(cx);
                            Pin::new(&mut body).poll_frame(cx)
                        })
                        .await;
                        let data = frame.unwrap().unwrap().into_data().unwrap();
                        items.extend(decoder.push(data).unwrap());
                    }
                    assert_eq!(items, [Item::Event(tick(1)), Item::Event(tick(2))]);
                });
            }

            #[test]
            fn an_idle_stream_sends_keep_alive_comments() {
                run(|transport| async move {
                    let config = StreamConfig {
                        keep_alive: Duration::from_millis(50),
                        ..StreamConfig::default()
                    };
                    let handler = events_handler(config, |sender, _cx| async move {
                        pause(400).await;
                        sender.send(&tick(0)).await.unwrap();
                    });
                    let server = transport.serve(handler, Config::default()).await.unwrap();
                    let client = transport.client(ClientConfig::default());
                    let response = client
                        .send(
                            Request::builder()
                                .uri(uri(server.local_addr()))
                                .body(Body::empty())
                                .unwrap(),
                            SendOptions::default(),
                        )
                        .await
                        .unwrap();
                    let (events, raw) = read_events(response.into_body(), 1).await;
                    assert_eq!(events, [tick(0)]);
                    let comments = raw.matches(": keep-alive").count();
                    assert!(
                        comments >= 3,
                        "expected several keep-alives in 400 ms, saw {comments}"
                    );
                    server.shutdown(Duration::from_secs(1)).await;
                });
            }

            #[test]
            fn a_client_that_leaves_ends_the_producer() {
                run(|transport| async move {
                    let ended = Arc::new(AtomicBool::new(false));
                    let sent = Arc::new(AtomicUsize::new(0));
                    let (flag, count) = (Arc::clone(&ended), Arc::clone(&sent));
                    let handler = events_handler(StreamConfig::default(), move |sender, _cx| {
                        let (flag, count) = (Arc::clone(&flag), Arc::clone(&count));
                        async move {
                            // Set when the producer ends, whether it noticed or was cancelled with the request.
                            let _ended = EndedOnDrop(flag);
                            let mut index = 0;
                            while sender.send(&tick(index)).await.is_ok() {
                                count.fetch_add(1, Ordering::SeqCst);
                                index += 1;
                                pause(5).await;
                            }
                        }
                    });
                    let server = transport.serve(handler, Config::default()).await.unwrap();
                    let mut io = transport.connect(server.local_addr()).await.unwrap();
                    raw_write(&mut io, b"GET /events HTTP/1.1\r\nHost: t\r\n\r\n").await;
                    while sent.load(Ordering::SeqCst) < 3 {
                        pause(5).await;
                    }
                    drop(io);
                    for _ in 0..200 {
                        if ended.load(Ordering::SeqCst) {
                            break;
                        }
                        pause(10).await;
                    }
                    assert!(
                        ended.load(Ordering::SeqCst),
                        "the producer kept running after the client left"
                    );
                    server.shutdown(Duration::from_secs(1)).await;
                });
            }

            async fn raw_write(io: &mut Box<dyn turul_http::conformance::RawIo>, data: &[u8]) {
                let mut written = 0;
                while written < data.len() {
                    written += poll_fn(|cx| Pin::new(&mut **io).poll_write(cx, &data[written..]))
                        .await
                        .unwrap();
                }
            }

            #[test]
            fn a_client_that_stops_reading_is_cut_off_and_sees_an_error_not_a_clean_end() {
                run(|transport| async move {
                    let outcome = Arc::new(std::sync::Mutex::new(None));
                    let slot = Arc::clone(&outcome);
                    let config = StreamConfig {
                        capacity: 2,
                        send_grace: Duration::from_millis(300),
                        keep_alive: Duration::from_secs(60),
                        ..StreamConfig::default()
                    };
                    let handler = events_handler(config, move |sender, _cx| {
                        let slot = Arc::clone(&slot);
                        async move {
                            let big = Event {
                                data: "x".repeat(32 * 1024),
                                ..Event::default()
                            };
                            let result = loop {
                                if let Err(error) = sender.send(&big).await {
                                    break error;
                                }
                            };
                            *slot.lock().unwrap() = Some(matches!(result, SendError::SlowClient));
                        }
                    });
                    let server = transport.serve(handler, Config::default()).await.unwrap();
                    let mut io = transport.connect(server.local_addr()).await.unwrap();
                    raw_write(&mut io, b"GET /events HTTP/1.1\r\nHost: t\r\n\r\n").await;
                    for _ in 0..300 {
                        if outcome.lock().unwrap().is_some() {
                            break;
                        }
                        pause(20).await;
                    }
                    assert_eq!(
                        *outcome.lock().unwrap(),
                        Some(true),
                        "the slow client was not cut off"
                    );

                    // Now read what the server sent: the connection must end without the chunked stream's terminating chunk.
                    let mut all = Vec::new();
                    let mut buffer = vec![0u8; 64 * 1024];
                    loop {
                        match poll_fn(|cx| Pin::new(&mut *io).poll_read(cx, &mut buffer)).await {
                            Ok(0) | Err(_) => break,
                            Ok(read) => all.extend_from_slice(&buffer[..read]),
                        }
                    }
                    assert!(
                        !all.ends_with(b"0\r\n\r\n"),
                        "the cut-off stream ended as if it had finished"
                    );
                    server.shutdown(Duration::from_secs(1)).await;
                });
            }

            #[test]
            fn shutdown_ends_a_stream_cleanly() {
                run(|transport| async move {
                    let handler =
                        events_handler(StreamConfig::default(), |sender, cx| async move {
                            sender.send(&tick(0)).await.unwrap();
                            cx.cancelled().await;
                        });
                    let server = transport.serve(handler, Config::default()).await.unwrap();
                    let client = transport.client(ClientConfig::default());
                    let response = client
                        .send(
                            Request::builder()
                                .uri(uri(server.local_addr()))
                                .body(Body::empty())
                                .unwrap(),
                            SendOptions::default(),
                        )
                        .await
                        .unwrap();
                    let reader =
                        RuntimeHandle::current().spawn(read_events(response.into_body(), 10));
                    pause(100).await;
                    server.shutdown(Duration::from_secs(10)).await;
                    let (events, _) = reader.await.unwrap();
                    assert_eq!(
                        events,
                        [tick(0)],
                        "the stream did not end cleanly with the events it had sent"
                    );
                });
            }

            #[test]
            fn an_event_over_the_limit_is_refused_to_the_sender() {
                run(|_transport| async move {
                    let config = StreamConfig {
                        limits: turul_http::Limits {
                            max_sse_event_bytes: 64,
                            ..turul_http::Limits::default()
                        },
                        ..StreamConfig::default()
                    };
                    let (sender, _body) =
                        EventStream::channel(config, &turul_rt::CancellationToken::new());
                    let error = sender
                        .send(&Event {
                            data: "y".repeat(100),
                            ..Event::default()
                        })
                        .await
                        .unwrap_err();
                    assert!(matches!(error, SendError::Encode(_)));
                });
            }
        }
    };
}

suite!(tokio, "tokio", false);
suite!(native, "native", false);
suite!(tokio_tls, "tokio", true);
suite!(native_tls, "native", true);
