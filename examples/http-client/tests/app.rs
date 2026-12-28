use std::time::Duration;

use example_http_client::serve;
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
fn a_connection_is_reused_and_a_deadline_or_a_token_ends_a_stuck_request() -> Result<(), Error> {
    run(async {
        let handle = RuntimeHandle::current();
        let (server, client) = start().await?;
        let get = |path: &str| {
            Request::builder()
                .uri(format!("http://{}{path}", server.local_addr()))
                .body(Body::empty())
        };

        let mut ports = Vec::new();
        for _ in 0..2 {
            let response = client.send(get("/port")?, SendOptions::default()).await?;
            ports.push(response.into_body().collect(64).await?);
        }
        assert_eq!(ports[0], ports[1], "the pooled connection was reused");
        assert_eq!(client.idle_connections(), 1);

        let late = SendOptions {
            deadline: Some(handle.now() + Duration::from_millis(100)),
            cancel: None,
        };
        let timed_out = client.send(get("/stuck")?, late).await;
        assert!(matches!(timed_out, Err(HttpError::Timeout)));

        let token = CancellationToken::new();
        let stopper = token.clone();
        let later = handle.clone();
        handle.spawn(async move {
            later
                .sleep_until(later.now() + Duration::from_millis(50))
                .await;
            stopper.cancel();
        });
        let options = SendOptions {
            deadline: None,
            cancel: Some(token),
        };
        let cancelled = client.send(get("/stuck")?, options).await;
        assert!(matches!(cancelled, Err(HttpError::Cancelled)));
        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}
