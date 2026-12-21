//! Every workload passes against the server and leaves no handler behind; a wrong answer is counted as a failure.

use std::time::Duration;

use turul_http::hyper::{Config, Server};
use turul_http::{Body, Request, RequestContext, Response};
use turul_http_rpc::{FRAMES, Runtime, Workload, drive, start};
#[cfg(feature = "native")]
use turul_rt_native as backend;
#[cfg(not(feature = "native"))]
use turul_rt_tokio as backend;

const RUN: Duration = Duration::from_millis(300);

#[test]
fn every_workload_is_answered_correctly_and_leaves_nothing_in_flight() {
    let runtime = Runtime::multi_thread(2).expect("a runtime");
    let handle = runtime.handle();
    runtime.block_on(async {
        let server = start(&handle).await.expect("a server");
        for name in [
            "unary",
            "concurrent",
            "notify",
            "batch",
            "stream",
            "disconnect",
            "cancel",
            "mixed",
        ] {
            let workload = Workload::parse(name).expect("a workload");
            let report = drive(
                handle.clone(),
                server.local_addr(),
                workload,
                4,
                Duration::ZERO,
                RUN,
            )
            .await;
            assert_eq!(report.failures, 0, "{name}: {:?}", report.first_failure);
            assert!(report.operations > 0, "{name}");
            assert_eq!(report.live_after, Some(0), "{name}");
            if workload == Workload::Stream {
                let frames = u64::from(FRAMES);
                assert!(report.frames_per_second >= frames, "{name}");
            }
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}

#[test]
fn a_wrong_answer_is_a_failure() {
    let runtime = Runtime::multi_thread(2).expect("a runtime");
    let handle = runtime.handle();
    runtime.block_on(async {
        let listener = backend::net::TcpListener::bind(([127, 0, 0, 1], 0).into())
            .await
            .expect("a listener");
        let wrong = |_: Request<Body>, _: RequestContext| async { Response::new(Body::from("no")) };
        let server = Server::bind(listener, wrong, Config::default(), &handle).expect("a server");
        for workload in [Workload::Concurrent, Workload::Stream, Workload::Cancel] {
            let report = drive(
                handle.clone(),
                server.local_addr(),
                workload,
                2,
                Duration::ZERO,
                RUN,
            )
            .await;
            assert!(report.failures > 0, "{workload:?}");
            assert_eq!(report.operations, 0, "{workload:?}");
        }
        server.shutdown(Duration::from_secs(1)).await;
    });
}
