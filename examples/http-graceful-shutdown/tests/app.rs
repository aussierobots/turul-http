use std::time::Duration;

use example_http_graceful_shutdown::serve;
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

async fn start() -> Result<(Server, Client<TcpConnector<Net>>), Error> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(serve)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    Ok((server, client))
}

#[test]
fn shutdown_finishes_the_request_in_flight_and_ends_the_idle_stream() -> Result<(), Error> {
    run(async {
        let handle = RuntimeHandle::current();
        let (server, client) = start().await?;
        let get = |path: &str| {
            Request::builder()
                .uri(format!("http://{}{path}", server.local_addr()))
                .body(Body::empty())
        };
        let slow = handle.spawn(client.send(get("/slow")?, SendOptions::default()));
        let stream = client.send(get("/events")?, SendOptions::default()).await?;
        handle
            .sleep_until(handle.now() + Duration::from_millis(100))
            .await;

        let began = handle.now();
        server.shutdown(Duration::from_secs(10)).await;
        assert!(handle.now().duration_since(began) < Duration::from_secs(5));
        let finished = slow.await??.into_body().collect(64).await?;
        assert_eq!(&finished[..], b"finished");
        assert!(stream.into_body().collect(64).await?.is_empty());
        Ok(())
    })
}
