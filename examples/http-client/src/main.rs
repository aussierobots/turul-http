//! The client pools connections, so two requests to one server share one, and a deadline ends a request the server
//! never answers.

use std::time::Duration;

use example_http_client::serve;
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(serve)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let get = |path: &str| {
        Request::builder()
            .uri(format!("http://{}{path}", server.local_addr()))
            .body(Body::empty())
    };

    for _ in 0..2 {
        let response = client.send(get("/port")?, SendOptions::default()).await?;
        let port = response.into_body().collect(64).await?;
        println!("came from client port {}", String::from_utf8_lossy(&port));
    }

    let handle = RuntimeHandle::current();
    let options = SendOptions {
        deadline: Some(handle.now() + Duration::from_millis(100)),
        cancel: None,
    };
    if let Err(error) = client.send(get("/stuck")?, options).await {
        println!("a stuck request ended with: {error}");
    }
    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}
