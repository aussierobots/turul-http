//! Shutdown stops accepting, lets the request in flight finish, and ends a stream that watches the shutdown signal,
//! so it does not wait out its grace period.

use std::time::Duration;

use example_http_graceful_shutdown::serve;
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
    let handle = RuntimeHandle::current();
    let slow = handle.spawn(client.send(get("/slow")?, SendOptions::default()));
    let stream = client.send(get("/events")?, SendOptions::default()).await?;
    handle
        .sleep_until(handle.now() + Duration::from_millis(100))
        .await;

    let began = handle.now();
    server.shutdown(Duration::from_secs(10)).await;
    println!(
        "shutdown took {:?} of a 10 s grace period",
        handle.now().duration_since(began)
    );
    let finished = slow.await??.into_body().collect(64).await?;
    println!("in flight: {}", String::from_utf8_lossy(&finished));
    stream.into_body().collect(64).await?;
    println!("the idle stream ended cleanly");
    Ok(())
}
