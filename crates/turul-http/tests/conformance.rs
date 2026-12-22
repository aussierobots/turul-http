//! The transport conformance checks over the sockets of each backend, on both runtime flavours.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};

use turul_http::conformance::{CHECKS, SocketTransport, within};
use turul_rt::net::TcpListener;
use turul_rt::{BoxFuture, Runtime};

fn listen() -> BoxFuture<'static, io::Result<TcpListener>> {
    Box::pin(TcpListener::bind(([127, 0, 0, 1], 0).into()))
}

#[test]
fn every_check_passes_on_every_backend_and_flavour() {
    let mut failed = Vec::new();
    for backend in ["native", "tokio"] {
        for (flavour, workers) in [("multi-thread", Some(4)), ("current-thread", None)] {
            let builder = Runtime::builder().backend(backend);
            let runtime = match workers {
                Some(workers) => builder.worker_threads(workers),
                None => builder.current_thread(),
            }
            .build()
            .expect("the runtime builds");
            let transport = SocketTransport::new(
                runtime.handle(),
                runtime.net(),
                listen as fn() -> BoxFuture<'static, io::Result<TcpListener>>,
            );
            for check in CHECKS {
                let run = AssertUnwindSafe(|| {
                    runtime.block_on(within(&transport, (check.run)(&transport)))
                });
                if catch_unwind(run).is_err() {
                    failed.push(format!("{} on {backend} {flavour}", check.name));
                }
            }
        }
    }
    assert!(failed.is_empty(), "transport checks failed: {failed:?}");
}
