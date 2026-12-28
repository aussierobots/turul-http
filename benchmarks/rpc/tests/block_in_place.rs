//! With Tokio's `block_in_place` asked for, a call that computes without yielding hands its worker's other work to
//! another thread. A file of its own: asking for it is a setting of the whole process.
#![cfg(feature = "tokio-block-in-place")]

use std::time::Duration;

use turul_http_rpc::{check, start, use_block_in_place};
use turul_rt::{Runtime, RuntimeHandle};

#[test]
fn a_call_that_does_not_yield_leaves_its_worker_to_the_rest() {
    let runtime = Runtime::builder()
        .backend("tokio")
        .worker_threads(1)
        .build()
        .expect("a runtime");
    let net = runtime.net();
    use_block_in_place();
    runtime.block_on(async {
        let (server, meter) = start(&net, None, false, true, None)
            .await
            .expect("a server");
        let addr = server.local_addr();
        let call = |method: &str, params: &str| {
            format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{params}}}"#)
        };
        // About a second of computing on the only worker.
        let long = call("work", r#"{"rounds":400000000,"slice":0}"#);
        let computing = RuntimeHandle::current().spawn({
            let net = net.clone();
            async move { check(&net, addr, "/rpc", &long).await.map(drop) }
        });
        while meter.sample().in_place == 0 {
            RuntimeHandle::current()
                .sleep_until(RuntimeHandle::current().now() + Duration::from_millis(1))
                .await;
        }
        let status = call("status", "{}");
        check(&net, addr, "/rpc", &status).await.expect("an answer");
        assert_eq!(
            meter.sample().results,
            1,
            "answered beside the computing call"
        );
        computing
            .await
            .expect("a task")
            .expect("the computed answer");
        assert_eq!(meter.sample().in_place, 1);
        server.shutdown(Duration::from_secs(1)).await;
    });
}
