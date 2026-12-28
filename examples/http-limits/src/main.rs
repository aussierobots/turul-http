//! A server and a client with limits of their own: a second stream is refused while the first is open.

use example_http_limits::{client_limits, serve, server_limits};
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    let sum = response.into_body().collect(64).await?;
    println!("computed: {}", String::from_utf8_lossy(&sum));

    let first = client.send(get("/events")?, SendOptions::default()).await?;
    let second = client.send(get("/events")?, SendOptions::default()).await?;
    println!("streams: {}, then {}", first.status(), second.status());

    drop(first);
    server.shutdown(std::time::Duration::from_secs(1)).await;
    Ok(())
}
