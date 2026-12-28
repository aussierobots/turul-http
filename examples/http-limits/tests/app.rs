use std::time::Duration;

use example_http_limits::{client_limits, serve, server_limits};
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::Runtime;
use turul_rt::prelude::*;

type Error = Box<dyn std::error::Error>;

/// Runs a test on the backend `TURUL_BACKEND` names, and bounds its waits, so that a fault fails it instead of
/// hanging it.
fn run(test: impl Future<Output = Result<(), Error>>) -> Result<(), Error> {
    let runtime = Runtime::builder().build()?;
    let handle = runtime.handle();
    runtime.block_on(async move { handle.timeout(Duration::from_secs(60), test).await? })
}

#[test]
fn work_computes_on_the_requests_scope_and_a_second_stream_is_refused() -> Result<(), Error> {
    run(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
        let server = Server::builder()
            .listener(listener)
            .handler(serve)
            .config(server_limits())
            .build()?;
        let client = Client::builder()
            .connector(TcpConnector::new(Net::current()?))
            .config(client_limits())
            .build()?;
        let get = |path: &str| {
            Request::builder()
                .uri(format!("http://{}{path}", server.local_addr()))
                .body(Body::empty())
        };

        let response = client.send(get("/sum")?, SendOptions::default()).await?;
        assert_eq!(&response.into_body().collect(64).await?[..], b"500500");

        let first = client.send(get("/events")?, SendOptions::default()).await?;
        assert_eq!(first.status(), StatusCode::OK);
        let second = client.send(get("/events")?, SendOptions::default()).await?;
        assert_eq!(second.status(), StatusCode::SERVICE_UNAVAILABLE);
        second.into_body().collect(64).await?;

        drop(first);
        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}
