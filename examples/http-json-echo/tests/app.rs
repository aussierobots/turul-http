use std::time::Duration;

use example_http_json_echo::echo;
use serde_json::{Value, json};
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
    let server = Server::builder().listener(listener).handler(echo).build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    Ok((server, client))
}

#[test]
fn json_is_echoed_and_anything_else_is_refused() -> Result<(), Error> {
    run(async {
        let (server, client) = start().await?;
        for (body, expected) in [
            (r#"{"name":"turul","tags":[1,2]}"#, StatusCode::OK),
            ("not json", StatusCode::BAD_REQUEST),
        ] {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("http://{}/", server.local_addr()))
                .body(Body::from(body))?;
            let response = client.send(request, SendOptions::default()).await?;
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()["content-type"], "application/json");
            let reply: Value = serde_json::from_slice(&response.into_body().collect(4096).await?)?;
            if expected == StatusCode::OK {
                assert_eq!(reply["echo"], json!({ "name": "turul", "tags": [1, 2] }));
            } else {
                assert!(reply["error"].is_string());
            }
        }
        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}
