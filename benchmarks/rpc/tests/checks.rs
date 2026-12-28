//! Every workload verifies, over HTTP and dispatched directly; a wrong server does not; and a client that gives up
//! releases the handler that was working for it.

use std::time::Duration;

use turul_http::hyper::{Client, Server};
use turul_http::{
    Body, HttpClient, HttpError, Method, Request, RequestContext, Response, SendOptions,
    TcpConnector,
};
use turul_http_rpc::{
    Clients, FRAMES, LIVE_EVERY, Stats, Target, Workload, check, drive, follow, probe, start,
    stats, strict,
};
use turul_rt::net::Net;
use turul_rt::{CancellationToken, Runtime, RuntimeHandle};

const RUN: Duration = Duration::from_millis(300);
const WORKLOADS: [&str; 9] = [
    "unary",
    "concurrent",
    "notify",
    "batch",
    "stream",
    "disconnect",
    "cancel",
    "mixed",
    "ticks",
];

async fn verified(net: &Net, target: Target, workload: Workload) {
    let report = drive(net.clone(), target, workload, 4, None, Duration::ZERO, RUN).await;
    assert_eq!(report.verify(workload), Ok(()), "{workload:?} {target:?}");
    let usage = report.usage.expect("the window's cost");
    assert!(usage.served > 0 && usage.cpu_us > 0, "{usage:?}");
    if workload == Workload::Stream {
        assert!(report.frames_per_second >= u64::from(FRAMES));
    }
    if !matches!(target, Target::Http(_)) {
        return;
    }
    assert!(usage.writes > 0 && usage.reads > 0, "{usage:?}");
    match workload {
        Workload::Stream => {
            assert!(!report.first_micros.is_empty() && !report.gap_micros.is_empty());
        }
        Workload::Ticks => {
            assert_eq!(
                report.delivery_micros.len(),
                report.first_micros.len() * FRAMES as usize
            );
            // The frames are sent apart, so they are read apart.
            let gaps = &report.gap_micros;
            assert!(gaps[gaps.len() / 2] >= 1_000, "{gaps:?}");
        }
        Workload::Disconnect | Workload::Cancel => {
            assert!(!report.release_micros.is_empty());
        }
        _ => {}
    }
}

#[test]
fn every_workload_verifies_over_http_and_those_with_capacity_directly() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, _) = start(&net, None, true, true, None).await.expect("a server");
        for name in WORKLOADS {
            let workload = Workload::parse(name).expect("a workload");
            verified(&net, Target::Http(server.local_addr()), workload).await;
            if !workload.paced() {
                verified(&net, Target::Direct, workload).await;
            }
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn streams_verify_when_a_server_joins_their_frames() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, _) = start(&net, Some(16 * 1024), true, true, None)
            .await
            .expect("a server");
        for name in ["stream", "disconnect", "ticks"] {
            let workload = Workload::parse(name).expect("a workload");
            verified(&net, Target::Http(server.local_addr()), workload).await;
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn a_wrong_server_does_not_verify() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let listener = net
            .bind(([127, 0, 0, 1], 0).into())
            .await
            .expect("a listener");
        let wrong = |_: Request<Body>, _: RequestContext| async { Response::new(Body::from("no")) };
        let server = Server::builder()
            .listener(listener)
            .handler(wrong)
            .build()
            .expect("a server");
        for workload in [Workload::Concurrent, Workload::Stream, Workload::Cancel] {
            let target = Target::Http(server.local_addr());
            let report = drive(net.clone(), target, workload, 2, None, Duration::ZERO, RUN).await;
            assert!(report.failures > 0, "{workload:?}");
            // Giving up on a slow answer is what a `cancel` operation is, so a wrong server that is slower than the
            // patience passes operations. It is still caught by what it cannot say it did.
            if workload != Workload::Cancel {
                assert_eq!(report.operations, 0, "{workload:?}");
            }
            assert_eq!(report.server, None, "{workload:?}");
            assert!(report.verify(workload).is_err(), "{workload:?}");
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn an_offered_load_sends_every_scheduled_arrival() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, _) = start(&net, None, true, true, None).await.expect("a server");
        let target = Target::Http(server.local_addr());
        let report = drive(
            net.clone(),
            target,
            Workload::Concurrent,
            4,
            Some(200),
            Duration::ZERO,
            RUN,
        )
        .await;
        assert_eq!(report.verify(Workload::Concurrent), Ok(()));
        // Two hundred a second for 300 ms.
        assert_eq!(report.passed, 60);
        server.shutdown(Duration::from_secs(1)).await;
    });
}

/// Waits until the server's handlers have done what `reached` looks for.
async fn until(
    handle: &RuntimeHandle,
    net: &Net,
    server: &Server,
    reached: impl Fn(Stats) -> bool,
) -> Stats {
    for _ in 0..500 {
        let (now, _) = stats(handle, net, server.local_addr())
            .await
            .expect("the server says");
        if reached(now) {
            return now;
        }
        handle
            .sleep_until(handle.now() + Duration::from_millis(10))
            .await;
    }
    panic!(
        "the server never got there: {:?}",
        stats(handle, net, server.local_addr()).await
    );
}

fn post(server: &Server, path: &str, method: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(format!("http://{}{path}", server.local_addr()))
        .body(Body::from(format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"{method}"}}"#
        )))
        .expect("a request")
}

#[test]
fn cancelling_a_request_releases_the_handler_it_is_waiting_in() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    let handle = runtime.handle();
    runtime.block_on(async {
        let (server, _) = start(&net, None, true, true, None).await.expect("a server");
        let client = Client::builder()
            .connector(TcpConnector::new(net.clone()))
            .build()
            .expect("the runtime is named");
        let cancel = CancellationToken::new();
        let options = SendOptions {
            deadline: Some(handle.now() + Duration::from_secs(30)),
            cancel: Some(cancel.clone()),
        };
        let request = post(&server, "/rpc", "wait");
        let sent = handle.spawn(async move { client.send(request, options).await.map(drop) });

        let inside = until(&handle, &net, &server, |stats| stats.entered == 1).await;
        assert_eq!(
            (inside.released, inside.live),
            (0, 1),
            "the handler is active"
        );

        cancel.cancel();
        let outcome = sent.await.expect("the send ends");
        assert!(matches!(outcome, Err(HttpError::Cancelled)), "{outcome:?}");
        until(&handle, &net, &server, |stats| {
            stats.released == 1 && stats.live == 0
        })
        .await;
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn leaving_a_stream_releases_its_producer() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    let handle = runtime.handle();
    runtime.block_on(async {
        let (server, _) = start(&net, None, true, true, None).await.expect("a server");
        let client = Client::builder()
            .connector(TcpConnector::new(net.clone()))
            .build()
            .expect("the runtime is named");
        let options = SendOptions {
            deadline: Some(handle.now() + Duration::from_secs(30)),
            cancel: None,
        };
        let request = post(&server, "/rpc/stream", "stall");
        let response = client.send(request, options).await.expect("a response");
        let mut body = response.into_body();
        let first = std::future::poll_fn(|cx| {
            http_body::Body::poll_frame(std::pin::Pin::new(&mut body), cx)
        })
        .await;
        assert!(matches!(first, Some(Ok(_))), "the stream has started");

        let inside = until(&handle, &net, &server, |stats| stats.entered == 1).await;
        assert_eq!(
            (inside.released, inside.live),
            (0, 1),
            "the producer is active"
        );

        drop(body);
        until(&handle, &net, &server, |stats| {
            stats.released == 1 && stats.live == 0
        })
        .await;
        server.shutdown(Duration::from_secs(1)).await;
    });
}

/// The `agent` study offers a load only after its reply has passed `check`. `echo` posted to the streaming path was once
/// offered as a stream: it is answered `200`, with one error for its only event.
#[test]
fn a_load_that_is_answered_with_an_error_fails() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, meter) = start(&net, None, false, true, None)
            .await
            .expect("a server");
        let addr = server.local_addr();
        let call = |method: &str, params: &str| {
            format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{params}}}"#)
        };
        let notification =
            |method: &str| format!(r#"{{"jsonrpc":"2.0","method":"{method}","params":{{}}}}"#);

        for (path, body, events) in [
            ("/rpc", call("echo", r#"{"a":[1,2]}"#), 0),
            ("/rpc", call("status", "{}"), 0),
            ("/rpc", call("work", r#"{"rounds":1000,"slice":100}"#), 0),
            ("/rpc", notification("notify"), 0),
            ("/rpc/stream", call("stream", "{}"), FRAMES),
            ("/rpc/stream", call("stream-ready", "{}"), FRAMES),
            ("/rpc/stream", call("stream-woken", "{}"), FRAMES),
        ] {
            let checked = check(&net, addr, path, &body).await;
            assert_eq!(checked.map(|c| c.events), Ok(events), "{path} {body}");
        }
        let done = meter.sample();
        assert_eq!(
            (
                done.results,
                done.notified,
                done.streams,
                done.frames,
                done.finals,
                done.refused
            ),
            (3, 1, 3, 3 * u64::from(FRAMES), 3, 0)
        );

        for (what, path, body) in [
            (
                "a call offered as a stream",
                "/rpc/stream",
                call("echo", "{}"),
            ),
            ("a method nothing answers", "/rpc", call("list", "{}")),
            (
                "a stream asked for where calls are answered",
                "/rpc",
                call("stream", "{}"),
            ),
        ] {
            let checked = check(&net, addr, path, &body).await;
            assert!(checked.is_err(), "{what}: {checked:?}");
        }
        // A notification is answered alike whatever it names, so only the server can tell.
        let unknown = check(&net, addr, "/rpc", &notification("notifyy")).await;
        assert!(unknown.is_ok(), "{unknown:?}");
        assert_eq!(meter.sample().refused, 4);

        // Beside a load the replies are checked the same way, by kind.
        let loads = [
            ("/rpc".to_owned(), call("echo", "{}")),
            ("/rpc".to_owned(), notification("notify")),
            ("/rpc/stream".to_owned(), call("stream", "{}")),
            ("/rpc/stream".to_owned(), call("echo", "{}")),
        ];
        let seen = probe(&net, addr, &loads, Duration::from_millis(400))
            .await
            .expect("the loads are of a kind it knows");
        assert!(
            seen.unary > 0 && seen.notifications > 0 && seen.streams > 0 && seen.failures > 0,
            "{seen:?}"
        );
        server.shutdown(Duration::from_secs(1)).await;
    });
}

/// The ways a stream's frames can come to its producer differ in who wakes it and not in what is sent.
#[test]
fn every_stream_producer_sends_the_same_sixteen_events() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, _) = start(&net, None, false, true, None)
            .await
            .expect("a server");
        let client = Client::builder()
            .connector(TcpConnector::new(net.clone()))
            .build()
            .expect("the runtime is named");
        let mut bodies = Vec::new();
        for method in ["stream", "stream-ready", "stream-woken"] {
            let request = post(&server, "/rpc/stream", method);
            let response = client
                .send(request, SendOptions::default())
                .await
                .expect("a response");
            let body = response.into_body().collect(1 << 20).await;
            bodies.push(String::from_utf8(body.expect("the whole stream").to_vec()).expect("text"));
        }
        assert_eq!(
            bodies[0].matches("data: ").count(),
            FRAMES as usize,
            "{}",
            bodies[0]
        );
        assert_eq!(bodies[1], bodies[0]);
        assert_eq!(bodies[2], bodies[0]);
        server.shutdown(Duration::from_secs(1)).await;
    });
}

/// Clients that connect before the load starts are all served from the start, and the operations they connected with
/// are counted with the rest.
#[test]
fn a_load_whose_clients_connect_first_verifies() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, _) = start(&net, None, false, true, None)
            .await
            .expect("a server");
        for workload in [Workload::Concurrent, Workload::Notify] {
            let report = drive(
                net.clone(),
                Target::Http(server.local_addr()),
                workload,
                Clients {
                    count: 8,
                    connect_over: Duration::from_millis(100),
                },
                None,
                Duration::ZERO,
                RUN,
            )
            .await;
            assert_eq!(report.verify(workload), Ok(()), "{workload:?}");
            assert!(report.classes.is_empty(), "{:?}", report.classes);
            assert_eq!(report.usage.expect("the window's cost").writes, 0);
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn a_live_stream_stays_open_and_in_order() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, _) = start(&net, None, false, true, None)
            .await
            .expect("a server");
        let addr = server.local_addr();
        // At most two events a stream fall due inside the run; the third is due after it.
        let run = LIVE_EVERY * 5 / 2;
        let followed = follow(net.clone(), addr, 4, Duration::ZERO, Duration::ZERO, run).await;
        assert_eq!(followed.failures, 0, "{followed:?}");
        // A stream that was slow to open has one.
        assert!((4..=8).contains(&followed.events), "{followed:?}");
        assert_eq!(followed.unfinished, 0, "{followed:?}");
        assert_eq!(followed.late_micros.len(), followed.delivery_micros.len());
        assert_eq!(followed.due_micros.len(), followed.delivery_micros.len());
        server.shutdown(Duration::from_secs(1)).await;
        let gone = follow(net, addr, 1, Duration::ZERO, Duration::ZERO, run).await;
        assert_eq!(gone.failures, 1);
    });
}

#[test]
fn a_strict_check_reads_every_reply_and_the_server_counts_the_same() {
    let runtime = Runtime::builder()
        .worker_threads(2)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    runtime.block_on(async {
        let (server, meter) = start(&net, None, false, true, None)
            .await
            .expect("a server");
        let addr = server.local_addr();
        let call = |path: &str, method: &str| {
            let body = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{{}}}}"#);
            (path.to_owned(), body)
        };
        let notification = r#"{"jsonrpc":"2.0","method":"notify","params":{}}"#.to_owned();
        let loads = [
            call("/rpc", "echo"),
            ("/rpc".to_owned(), notification),
            call("/rpc/stream", "stream"),
        ];
        let seen = strict(&net, addr, &loads, 20, 4)
            .await
            .expect("known loads");
        assert_eq!(
            (seen.unary, seen.notifications, seen.streams, seen.failures),
            (20, 20, 20, 0),
            "{seen:?}"
        );
        let done = meter.sample();
        assert_eq!(
            (
                done.results,
                done.notified,
                done.streams,
                done.frames,
                done.finals,
                done.refused
            ),
            (20, 20, 20, 20 * u64::from(FRAMES), 20, 0)
        );
        // The original defect: a stream asked for with the method of a call.
        let wrong = [call("/rpc/stream", "echo")];
        let seen = strict(&net, addr, &wrong, 5, 2).await.expect("known loads");
        assert_eq!((seen.streams, seen.failures), (0, 5), "{seen:?}");
        server.shutdown(Duration::from_secs(1)).await;
    });
}
