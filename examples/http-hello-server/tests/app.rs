use std::time::Duration;

use example_http_hello_server::hello;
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
        .handler(hello)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    Ok((server, client))
}

#[test]
fn hello_answers_and_any_other_path_is_missing() -> Result<(), Error> {
    run(async {
        let (server, client) = start().await?;
        for (path, expected) in [
            ("/hello", StatusCode::OK),
            ("/elsewhere", StatusCode::NOT_FOUND),
        ] {
            let request = Request::builder()
                .uri(format!("http://{}{path}", server.local_addr()))
                .body(Body::empty())?;
            let response = client.send(request, SendOptions::default()).await?;
            assert_eq!(response.status(), expected);
            let body = response.into_body().collect(1024).await?;
            assert_eq!(body.starts_with(b"hello from request "), path == "/hello");
        }
        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}
